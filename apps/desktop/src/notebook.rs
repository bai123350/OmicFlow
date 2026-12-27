//! Explicit, desktop-only interactive analysis. No notebook action is exposed
//! to the model. A run identifies a saved source by scope, revision and cell id.
mod dependencies;
mod kernel;
pub(crate) mod publication;
mod replay;
mod snapshot;
#[cfg(test)]
mod tests;

use crate::{
    agent::dispatcher::Dispatcher,
    models,
    project_permissions::{self, Capability},
    projects::ProjectStore,
    servers::ssh,
    storage::chat::ChatStore,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Instant,
};
use tauri::State;
use uuid::Uuid;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_notebooks (
    project TEXT NOT NULL,
    session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
    language TEXT NOT NULL,
    revision INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (project, session, language))";
const STALE: &str = "分析笔记或内核已变化，请重新打开后核对。";
const BUSY: &str = "内核正在执行，请等待该单元完成。";
const SENSITIVE: &str = "分析内容包含已配置的 API 密钥，已阻止读取或写入。";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
enum Language {
    Python,
    R,
}

impl Language {
    fn name(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::R => "r",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    project: String,
    session: i64,
    language: Language,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    language: Language,
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Load,
    Rehearse {
        revision: i64,
        tolerance: f64,
    },
    Reproduce {
        revision: i64,
        tolerance: f64,
        approval: String,
    },
    Preview {
        revision: i64,
        selections: Vec<snapshot::Selection>,
    },
    Save {
        revision: i64,
        host: String,
        workdir: String,
        cells: Vec<Input>,
    },
    Run {
        revision: i64,
        id: String,
        epoch: Option<String>,
    },
    Reset {
        revision: i64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: String,
    code: String,
}

#[derive(Serialize, Deserialize)]
struct Cell {
    id: String,
    code: String,
    output: Option<Output>,
    #[serde(default)]
    stale: bool,
}

#[derive(Serialize, Deserialize)]
struct Output {
    epoch: String,
    count: u32,
    ok: bool,
    text: String,
    image: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Book {
    host: String,
    workdir: String,
    cells: Vec<Cell>,
}

impl Book {
    fn target(&self, routes: &Dispatcher) -> Result<(), String> {
        if !routes.helpers().contains_key(&self.host) {
            return Err("请先选择已登记的 Linux 服务器。".into());
        }
        ssh::validate_host(&self.host)?;
        if !self.workdir.starts_with('/')
            || self.workdir.len() > 2048
            || self.workdir.chars().any(char::is_control)
        {
            return Err("运行前请填写远端绝对工作目录。".into());
        }
        Ok(())
    }

    #[cfg(test)]
    fn inputs(&self) -> Vec<Input> {
        self.cells
            .iter()
            .map(|cell| Input {
                id: cell.id.clone(),
                code: cell.code.clone(),
            })
            .collect()
    }

    fn edit(
        &mut self,
        language: Language,
        host: String,
        workdir: String,
        cells: Vec<Input>,
    ) -> Result<(), String> {
        if !host.is_empty() {
            ssh::validate_host(&host)?;
        }
        if (!workdir.is_empty() && !workdir.starts_with('/'))
            || workdir.len() > 2048
            || workdir.chars().any(char::is_control)
        {
            return Err("请填写有效的 Linux 绝对路径。".into());
        }
        let mut ids = HashSet::new();
        if cells.is_empty()
            || cells.len() > 32
            || cells.iter().any(|cell| {
                Uuid::parse_str(&cell.id).is_err()
                    || !ids.insert(&cell.id)
                    || cell.code.len() > 32 * 1024
                    || cell.code.contains('\0')
            })
            || cells.iter().map(|cell| cell.code.len()).sum::<usize>() > 256 * 1024
        {
            return Err(
                "请保留 1 到 32 个有效单元，每个最多 32 KiB，代码总计最多 256 KiB。".into(),
            );
        }
        let moved_target = self.host != host || self.workdir != workdir;
        let mut changed: HashSet<String> = self
            .cells
            .iter()
            .filter(|cell| !ids.contains(&cell.id))
            .map(|cell| cell.id.clone())
            .collect();
        let mut previous = std::mem::take(&mut self.cells);
        let mut last = None;
        // Outputs can only come from the saved record. Match by id so an
        // insertion or deletion does not shift unrelated results.
        let mut reorder = false;
        let updated: Vec<Cell> = cells
            .into_iter()
            .map(|Input { id, code }| {
                if let Some((i, old)) = previous.iter_mut().enumerate().find(|(_, c)| c.id == id) {
                    reorder |= last.is_some_and(|n| n > i);
                    last = Some(i);
                    if moved_target || old.code != code {
                        changed.insert(id.clone());
                    }
                    Cell {
                        id,
                        code,
                        output: old.output.take(),
                        stale: old.stale,
                    }
                } else {
                    changed.insert(id.clone());
                    Cell {
                        id,
                        code,
                        output: None,
                        stale: false,
                    }
                }
            })
            .collect();
        if reorder {
            changed.extend(updated.iter().map(|cell| cell.id.clone()));
        }
        dependencies::propagate(language, &previous, &mut changed);
        dependencies::propagate(language, &updated, &mut changed);
        *self = Self {
            host,
            workdir,
            cells: updated,
        };
        self.invalidate(&changed);
        Ok(())
    }

    fn invalidate(&mut self, changed: &HashSet<String>) {
        for cell in &mut self.cells {
            if changed.contains(&cell.id) {
                cell.stale =
                    (cell.output.take().is_some() || cell.stale) && !cell.code.trim().is_empty();
            }
        }
    }

    fn running(&mut self, language: Language, id: String) {
        let mut changed = HashSet::from([id]);
        dependencies::propagate(language, &self.cells, &mut changed);
        self.invalidate(&changed);
    }

    fn check_keys(&self, keys: &models::CredentialSnapshot) -> Result<(), String> {
        if keys.contains_key(&self.host)
            || keys.contains_key(&self.workdir)
            || self.cells.iter().any(|c| {
                keys.contains_key(&c.code)
                    || c.output
                        .as_ref()
                        .is_some_and(|o| keys.contains_key(&o.text))
            })
        {
            return Err(SENSITIVE.into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Record {
    revision: i64,
    book: Book,
}

fn active(db: &Connection, scope: &Key) -> Result<(), String> {
    db.query_row(
        "SELECT id FROM desktop_chat_sessions WHERE id=?1 AND snapshot IS NULL",
        [scope.session],
        |_| Ok(()),
    )
    .map_err(|_| "科研会话已切换，请重新打开会话。".into())
}

fn load(db: &Connection, scope: &Key) -> Result<Record, String> {
    db.execute_batch(TABLE).map_err(|e| e.to_string())?;
    active(db, scope)?;
    let row: Option<(i64,String)> = db.query_row(
        "SELECT revision,body FROM desktop_notebooks WHERE project=?1 AND session=?2 AND language=?3",
        params![scope.project,scope.session,scope.language.name()],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional().map_err(|e| e.to_string())?;
    let Some((revision, body)) = row else {
        return Ok(Record {
            revision: 0,
            book: Book {
                host: String::new(),
                workdir: String::new(),
                cells: vec![Cell {
                    id: Uuid::new_v4().to_string(),
                    code: String::new(),
                    output: None,
                    stale: false,
                }],
            },
        });
    };
    Ok(Record {
        revision,
        book: serde_json::from_str(&body).map_err(|_| "本地分析笔记格式无效。")?,
    })
}

fn persist(db: &mut Connection, scope: &Key, record: &mut Record) -> Result<(), String> {
    let body = serde_json::to_string(&record.book).map_err(|e| e.to_string())?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    active(&tx, scope)?;
    let rows = tx
        .execute(
            "INSERT INTO desktop_notebooks(project,session,language,revision,body)
         VALUES(?1,?2,?3,?4+1,?5) ON CONFLICT(project,session,language)
         DO UPDATE SET revision=excluded.revision,body=excluded.body WHERE revision=?4",
            params![
                scope.project,
                scope.session,
                scope.language.name(),
                record.revision,
                body
            ],
        )
        .map_err(|e| e.to_string())?;
    if rows != 1 {
        return Err(STALE.into());
    }
    tx.commit().map_err(|e| e.to_string())?;
    record.revision += 1;
    Ok(())
}

impl Record {
    async fn write(mut self, store: &ChatStore, scope: &Key) -> Result<Self, String> {
        let key = scope.clone();
        store
            .run(move |mut db| {
                persist(&mut db, &key, &mut self)?;
                Ok(self)
            })
            .await
    }
}

#[derive(Clone, Serialize)]
struct StateView {
    epoch: String,
    count: u32,
    variables: String,
}

struct Live {
    process: kernel::Process,
    revision: i64,
    state: StateView,
}

#[derive(Serialize)]
pub(crate) struct View {
    #[serde(flatten)]
    record: Record,
    live: Option<StateView>,
    warning: Option<String>,
    dependencies: Vec<dependencies::Dependencies>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Reply {
    Book(View),
    Preview(snapshot::Snapshot),
    Reproduction(serde_json::Value),
}

type Slot = Arc<tokio::sync::Mutex<Option<Live>>>;

#[derive(Default)]
pub(crate) struct Kernels(Mutex<HashMap<Key, (Instant, Slot)>>, replay::Reviews);

impl Kernels {
    fn slot(&self, scope: &Key) -> Result<Slot, String> {
        let mut all = self.0.lock().map_err(|_| BUSY)?;
        if !all.contains_key(scope) && all.len() >= 8 {
            let key = all
                .iter()
                .filter(|(_, (_, slot))| Arc::strong_count(slot) == 1)
                .min_by_key(|(_, (last, _))| last)
                .map(|(key, _)| key.clone())
                .ok_or(BUSY)?;
            all.remove(&key);
        }
        let (last, slot) = all
            .entry(scope.clone())
            .or_insert_with(|| (Instant::now(), Slot::default()));
        *last = Instant::now();
        Ok(Arc::clone(slot))
    }
}

#[tauri::command]
pub(crate) async fn interactive_notebook(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
    kernels: State<'_, Kernels>,
) -> Result<Reply, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let scope = Key {
        project: project_path,
        session: session_id,
        language: request.language,
    };
    let slot = kernels.slot(&scope)?;
    let mut live = slot.try_lock().map_err(|_| BUSY)?;
    let key = scope.clone();
    let mut record = store
        .run(move |mut db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let record = load(&tx, &key)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(record)
        })
        .await?;
    let keys = models::CredentialSnapshot::read();
    record.book.check_keys(&keys)?;
    if let Action::Rehearse {
        revision,
        tolerance,
    }
    | Action::Reproduce {
        revision,
        tolerance,
        ..
    } = &request.action
    {
        if *revision != record.revision || *revision == 0 {
            return Err(STALE.into());
        }
        record.book.target(&routes)?;
        let plan = replay::plan(&scope, &record, *tolerance)?;
        if let Action::Reproduce { approval, .. } = &request.action {
            project_permissions::ensure(&store, Some(&scope.project), Capability::PowerShell)
                .await?;
            kernels.1.consume(&scope, &plan, approval)?;
            let report = replay::run(
                &record.book,
                scope.language,
                *tolerance,
                &keys,
                Some((&store, &scope, &routes)),
            )
            .await?;
            return Ok(Reply::Reproduction(report));
        }
        return kernels.1.preview(&scope, plan).map(Reply::Reproduction);
    }
    if live.as_mut().is_some_and(|k| {
        k.revision != record.revision || !k.process.alive() || keys.contains_key(&k.state.variables)
    }) {
        *live = None;
    }
    let mut warning = None;
    match request.action {
        Action::Rehearse { .. } | Action::Reproduce { .. } => unreachable!(),
        Action::Load => (),
        Action::Preview {
            revision,
            selections,
        } => {
            return snapshot::preview(
                &record,
                scope.language,
                revision,
                selections,
                live.as_ref().map(|k| k.state.epoch.as_str()),
            )
            .map(Reply::Preview);
        }
        Action::Save { revision, .. }
        | Action::Run { revision, .. }
        | Action::Reset { revision }
            if revision != record.revision =>
        {
            return Err(STALE.into())
        }
        Action::Reset { .. } => {
            *live = None;
            record = record.write(&store, &scope).await?;
        }
        Action::Save {
            host,
            workdir,
            cells,
            ..
        } => {
            let changed = record.book.host != host || record.book.workdir != workdir;
            record.book.edit(scope.language, host, workdir, cells)?;
            record.book.check_keys(&keys)?;
            record = record.write(&store, &scope).await?;
            if changed {
                *live = None;
            }
        }
        Action::Run { id, epoch, .. } => {
            if live.as_ref().map(|k| &k.state.epoch) != epoch.as_ref() {
                return Err(STALE.into());
            }
            project_permissions::ensure(&store, Some(&scope.project), Capability::PowerShell)
                .await?;
            record.book.target(&routes)?;
            let index = record
                .book
                .cells
                .iter()
                .position(|c| c.id == id && !c.code.trim().is_empty())
                .ok_or("请选择有代码的已保存单元。")?;
            dependencies::ready(scope.language, &record.book.cells, index, epoch.as_deref())?;
            // Claim the revision before sending code. Failed/unknown runs are
            // never retried automatically, even if result persistence fails.
            record.book.running(scope.language, id);
            record = record.write(&store, &scope).await?;
            let mut current = match live.take() {
                Some(current) => current,
                None => Live {
                    process: match kernel::Process::start(&record.book, scope.language) {
                        Ok(process) => process,
                        Err(message) => {
                            return Ok(Reply::Book(View {
                                dependencies: dependencies::graph(
                                    scope.language,
                                    &record.book.cells,
                                ),
                                record,
                                live: None,
                                warning: Some(message),
                            }))
                        }
                    },
                    revision: record.revision,
                    state: StateView {
                        epoch: Uuid::new_v4().to_string(),
                        count: 0,
                        variables: String::new(),
                    },
                },
            };
            match current.process.cell(&record.book.cells[index].code).await {
                Ok(frame)
                    if keys.contains_key(&frame.text) || keys.contains_key(&frame.variables) =>
                {
                    warning = Some(SENSITIVE.into());
                }
                Ok(frame) => {
                    current.state.variables = frame.variables;
                    current.state.count += 1;
                    record.book.cells[index].stale = !frame.ok;
                    record.book.cells[index].output = Some(Output {
                        epoch: current.state.epoch.clone(),
                        count: current.state.count,
                        ok: frame.ok,
                        text: frame.text,
                        image: frame.image,
                    });
                    record = record.write(&store, &scope).await.map_err(|e| {
                        format!("单元已执行，但未能保存输出。请先检查远端文件。{e}")
                    })?;
                    *live = Some(current);
                }
                Err(message) => warning = Some(message),
            }
        }
    }
    if let Some(live) = live.as_mut() {
        live.revision = record.revision;
    }
    Ok(Reply::Book(View {
        dependencies: dependencies::graph(scope.language, &record.book.cells),
        record,
        live: live.as_ref().map(|k| k.state.clone()),
        warning,
    }))
}
