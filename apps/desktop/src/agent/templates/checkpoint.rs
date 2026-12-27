use super::{Step, WorkflowTemplate};
use crate::agent::specialists;
use crate::{
    models::ModelSelection,
    projects::ProjectStore,
    storage::{chat::ChatStore, report_exports::active_session},
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tauri::State;

#[cfg(test)]
mod tests;

const STALE: &str = "工作流记录已变化、正在执行或不存在，请刷新后重新核对。";

fn db(e: rusqlite::Error) -> String {
    format!("无法保存工作流进度：{e}")
}

fn schema(c: &Connection) -> Result<(), String> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS workflow_retention(
        project TEXT NOT NULL, session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
        review INTEGER NOT NULL, PRIMARY KEY(project,session));
        CREATE TABLE IF NOT EXISTS workflow_checkpoints(
        project TEXT NOT NULL, session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
        id TEXT NOT NULL PRIMARY KEY, digest TEXT NOT NULL, body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS workflow_checkpoint_scope ON workflow_checkpoints(project,session);").map_err(db)
}

pub(crate) fn clear(c: &Connection, session: i64) -> Result<(), String> {
    schema(c)?;
    c.execute(
        "DELETE FROM workflow_checkpoints WHERE session=?1",
        [session],
    )
    .map_err(db)?;
    c.execute("DELETE FROM workflow_retention WHERE session=?1", [session])
        .map_err(db)?;
    Ok(())
}

fn digest(data: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).expect("plain workflow data"))
    )
}

// The provider may receive both values for a workflow step. Capture the turn's
// frozen context before entering ChatStore::run, whose worker has no task locals.
pub(super) fn background() -> Result<String, String> {
    let keys = crate::models::CredentialSnapshot::read();
    let mut fields = json!({});
    crate::project_context::attach(&mut fields, &keys)?;
    let habits = crate::user_habits::for_request(|text| keys.contains_key(text));
    Ok(digest((fields, habits)))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Unknown,
    Failed,
    Done,
    Omitted,
    Waiting,
    Approved,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    signature: String,
    status: Status,
    answer: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    attempt: String,
    template: String,
    model: String,
    binding: String,
    material: Option<String>,
    review: bool,
    steps: BTreeMap<String, Entry>,
}

#[derive(Clone)]
struct Key {
    project: String,
    session: i64,
    id: String,
}

fn decode(key: &Key, hash: &str, body: &str) -> Result<Snapshot, String> {
    if digest((&key.project, key.session, &key.id, body)) != hash {
        return Err(STALE.into());
    }
    serde_json::from_str(body).map_err(|_| STALE.into())
}

impl Key {
    fn read(&self, c: &Connection, expected: Option<&str>) -> Result<Snapshot, String> {
        active_session(c, Some(self.session))?;
        let (hash,body):(String,String)=c.query_row("SELECT digest,body FROM workflow_checkpoints WHERE project=?1 AND session=?2 AND id=?3",
            params![self.project,self.session,self.id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db)?.ok_or(STALE)?;
        if expected.is_some_and(|old| old != hash) {
            return Err(STALE.into());
        }
        decode(self, &hash, &body)
    }

    fn write(&self, c: &Connection, s: &Snapshot, new: bool) -> Result<(), String> {
        let body = serde_json::to_string(s).map_err(|_| STALE)?;
        let hash = digest((&self.project, self.session, &self.id, &body));
        let sql = if new {
            "INSERT INTO workflow_checkpoints(project,session,id,digest,body) VALUES(?1,?2,?3,?4,?5)"
        } else {
            "UPDATE workflow_checkpoints SET digest=?4,body=?5 WHERE project=?1 AND session=?2 AND id=?3"
        };
        if c.execute(
            sql,
            params![self.project, self.session, self.id, hash, body],
        )
        .map_err(|_| STALE)?
            != 1
        {
            return Err(STALE.into());
        }
        Ok(())
    }

    fn delete(&self, c: &Connection) -> Result<(), String> {
        c.execute(
            "DELETE FROM workflow_checkpoints WHERE project=?1 AND session=?2 AND id=?3",
            params![self.project, self.session, self.id],
        )
        .map_err(db)?;
        Ok(())
    }
}

fn retention(c: &Connection, project: &str, session: i64) -> Result<Option<bool>, String> {
    c.query_row(
        "SELECT review FROM workflow_retention WHERE project=?1 AND session=?2",
        params![project, session],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

// A resume reference cannot collide with a user-defined template id. Its digest is consumed
// by the write transaction taking ownership, before any model requests are dispatched.
pub(super) fn route(id: &str) -> Result<(&str, Option<(&str, &str)>), String> {
    let Some(rest) = id.strip_prefix("resume:") else {
        return Ok((id, None));
    };
    let mut parts = rest.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(template), Some(root), Some(hash), None)
            if kagent_core::agent::valid_request_id(root) && hash.len() == 64 =>
        {
            Ok((template, Some((root, hash))))
        }
        _ => Err(STALE.into()),
    }
}

pub(super) struct Handle {
    key: Key,
    initial: Snapshot,
    signatures: BTreeMap<String, String>,
}

pub(super) enum Plan {
    Reuse(String),
    Wait,
    Send,
}

impl Handle {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin(
        c: &Connection,
        store: &ChatStore,
        project: Option<&str>,
        session: i64,
        request: &str,
        resume: Option<(&str, &str)>,
        template: &WorkflowTemplate,
        experts: &BTreeMap<String, specialists::Specialist>,
        model: &ModelSelection,
        material: &str,
        context: &str,
    ) -> Result<Option<Self>, String> {
        let Some(project) = project else {
            return if resume.is_some() {
                Err(STALE.into())
            } else {
                Ok(None)
            };
        };
        active_session(c, Some(session))?;
        schema(c)?;
        let key = Key {
            project: project.to_owned(),
            session,
            id: resume.map_or(request, |r| r.0).to_owned(),
        };
        let binding = digest((project, session, &template.id, model, material, context));
        let policy = retention(c, project, session)?;
        let mut initial = if let Some((_, hash)) = resume {
            let old = key.read(c, Some(hash))?;
            if old.binding != binding || old.template != template.id {
                return Err("请核对原项目、会话、模型配置、模板、完整材料、项目指令和全局习惯。上下文已改变时请新建工作流。".into());
            }
            if store.review_is_active(&old.attempt) || old.attempt == request || key.id == request {
                return Err(STALE.into());
            }
            if old.steps.values().any(|s| s.status == Status::Unknown) {
                return Err("有步骤结果未确认，请先在工作流恢复页核实。".into());
            }
            if old.steps.values().any(|s| s.status == Status::Omitted) {
                return Err("先前输出未获准留存。请重新提供完整原始材料并新建工作流。".into());
            }
            old
        } else {
            if c.query_row(
                "SELECT count(*) FROM workflow_checkpoints WHERE project=?1 AND session=?2",
                params![project, session],
                |r| r.get::<_, usize>(0),
            )
            .map_err(db)?
                >= 64
            {
                return Err("此会话已有 64 份未完成的工作流，请先在工作流恢复页处理。".into());
            }
            Snapshot {
                attempt: request.to_owned(),
                template: template.id.clone(),
                model: model.model.clone().unwrap_or_default(),
                material: policy.map(|_| material.to_owned()),
                binding,
                review: policy.unwrap_or(false),
                steps: BTreeMap::new(),
            }
        };
        initial.attempt = request.to_owned();
        let mut signatures: BTreeMap<String, String> = BTreeMap::new();
        for layer in template.layers()? {
            for index in layer {
                let step = &template.steps[index];
                let expert = step.specialist_id.as_ref().and_then(|id| experts.get(id));
                let parents: Vec<_> = step.depends_on.iter().map(|id| &signatures[id]).collect();
                let hash = digest((
                    &initial.binding,
                    &template.title,
                    &template.description,
                    step,
                    expert,
                    parents,
                ));
                signatures.insert(step.id.clone(), hash);
            }
        }
        initial.steps.retain(|id, _| signatures.contains_key(id));
        key.write(c, &initial, resume.is_none())?;
        Ok(Some(Self {
            key,
            initial,
            signatures,
        }))
    }

    // Chain full definitions (including ancestors) and full predecessor answers, even when
    // the provider sees bounded excerpts. An edited branch cannot reuse an old approval.
    fn signature(&self, step: &Step, outputs: &BTreeMap<String, String>) -> String {
        digest((
            &self.signatures[&step.id],
            step.depends_on
                .iter()
                .map(|id| &outputs[id])
                .collect::<Vec<_>>(),
        ))
    }

    pub(super) async fn plan(
        &self,
        store: &ChatStore,
        template: &WorkflowTemplate,
        step: &Step,
        outputs: &BTreeMap<String, String>,
    ) -> Result<Plan, String> {
        let signature = self.signature(step, outputs);
        let prior = self
            .initial
            .steps
            .get(&step.id)
            .filter(|old| old.signature == signature);
        if let Some(Entry {
            status: Status::Done,
            answer: Some(answer),
            ..
        }) = prior
        {
            return Ok(Plan::Reuse(answer.clone()));
        }
        let terminal = !step.depends_on.is_empty()
            && !template
                .steps
                .iter()
                .any(|s| s.depends_on.contains(&step.id));
        if self.initial.review && terminal && prior.is_none_or(|v| v.status != Status::Approved) {
            self.update(
                store,
                step,
                Entry {
                    signature,
                    status: Status::Waiting,
                    answer: None,
                },
            )
            .await?;
            return Ok(Plan::Wait);
        }
        Ok(Plan::Send)
    }

    async fn update(&self, store: &ChatStore, step: &Step, entry: Entry) -> Result<(), String> {
        let key = self.key.clone();
        let owner = self.initial.attempt.clone();
        let id = step.id.clone();
        store
            .run(move |mut c| {
                let tx = c
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(db)?;
                let mut s = key.read(&tx, None)?;
                if s.attempt != owner {
                    return Err(STALE.into());
                }
                s.steps.insert(id, entry);
                key.write(&tx, &s, false)?;
                tx.commit().map_err(db)
            })
            .await
    }

    pub(super) async fn intent(
        &self,
        store: &ChatStore,
        step: &Step,
        outputs: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.update(
            store,
            step,
            Entry {
                signature: self.signature(step, outputs),
                status: Status::Unknown,
                answer: None,
            },
        )
        .await
    }

    pub(super) async fn finish(
        &self,
        store: &ChatStore,
        step: &Step,
        outputs: &BTreeMap<String, String>,
        result: &Option<Result<String, String>>,
    ) -> Result<(), String> {
        let (status, answer) = match result {
            Some(Ok(answer))
                if self.initial.material.is_some()
                    && !crate::models::contains_provider_key(answer) =>
            {
                (Status::Done, Some(answer.clone()))
            }
            Some(Ok(_)) => (Status::Omitted, None),
            Some(Err(e))
                if !matches!(
                    e.as_str(),
                    "模型请求超时" | "模型连接失败，请检查网络和服务地址" | "模型响应接收中断"
                ) =>
            {
                (Status::Failed, None)
            }
            _ => return Ok(()), // No transport receipt. Never turn an interrupted send into an automatic retry.
        };
        self.update(
            store,
            step,
            Entry {
                signature: self.signature(step, outputs),
                status,
                answer,
            },
        )
        .await
    }

    pub(super) fn complete(self, c: &Connection) -> Result<(), String> {
        if self.key.read(c, None)?.attempt != self.initial.attempt {
            return Err(STALE.into());
        }
        self.key.delete(c)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    List,
    Allow {
        review: bool,
    },
    Revoke,
    Approve {
        id: String,
        digest: String,
        step: String,
    },
    ConfirmFailed {
        id: String,
        digest: String,
        step: String,
    },
    Discard {
        id: String,
        digest: String,
    },
}

pub(crate) fn apply(
    c: &Connection,
    store: &ChatStore,
    project: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    active_session(c, Some(session))?;
    schema(c)?;
    match &request {
        Request::List => {}
        Request::Allow { review } => {
            c.execute("INSERT OR REPLACE INTO workflow_retention(project,session,review) VALUES(?1,?2,?3)",params![project,session,review]).map_err(db)?;
        }
        Request::Revoke => {
            c.execute(
                "DELETE FROM workflow_retention WHERE project=?1 AND session=?2",
                params![project, session],
            )
            .map_err(db)?;
            c.execute(
                "DELETE FROM workflow_checkpoints WHERE project=?1 AND session=?2",
                params![project, session],
            )
            .map_err(db)?;
        }
        Request::Approve {
            id,
            digest,
            step: _,
        }
        | Request::ConfirmFailed {
            id,
            digest,
            step: _,
        }
        | Request::Discard { id, digest } => {
            let key = Key {
                project: project.into(),
                session,
                id: id.clone(),
            };
            let mut s = key.read(c, Some(digest))?;
            if store.review_is_active(&s.attempt) {
                return Err(STALE.into());
            }
            if let Request::Approve { step, .. } | Request::ConfirmFailed { step, .. } = &request {
                let e = s.steps.get_mut(step).ok_or(STALE)?;
                match (&request, &e.status) {
                    (Request::Approve { .. }, Status::Waiting) => e.status = Status::Approved,
                    (Request::ConfirmFailed { .. }, Status::Unknown) => e.status = Status::Failed,
                    _ => return Err(STALE.into()),
                }
                key.write(c, &s, false)?;
            } else {
                key.delete(c)?;
            }
        }
    }
    let mut query=c.prepare("SELECT id,digest,body FROM workflow_checkpoints WHERE project=?1 AND session=?2 ORDER BY rowid DESC").map_err(db)?;
    let mut rows = query.query(params![project, session]).map_err(db)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(db)? {
        let id: String = row.get(0).map_err(db)?;
        let hash: String = row.get(1).map_err(db)?;
        let body: String = row.get(2).map_err(db)?;
        let s = decode(
            &Key {
                project: project.into(),
                session,
                id: id.clone(),
            },
            &hash,
            &body,
        )?;
        items.push(json!({"id":id,"digest":hash,"template":s.template,"model":s.model,"material":s.material,
            "steps":s.steps,"active":store.review_is_active(&s.attempt),
            "resume":format!("resume:{}:{id}:{hash}",s.template)}));
    }
    Ok(json!({"review":retention(c,project,session)?,"items":items}))
}

#[tauri::command]
pub(crate) async fn workflow_checkpoints(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let current = store.inner().clone();
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let result = apply(&tx, &current, &project_path, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await
}
