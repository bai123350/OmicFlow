//! Shared by the desktop and the optional headless process. Snapshot reads
//! never call this worker. Only an explicit public topic creates a network job.
use super::*;
use crate::{network, research::discovery};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

#[derive(Serialize)]
pub(super) struct Monitor {
    pub(super) paused: bool,
    pending: bool,
    search: Option<String>,
    error: Option<String>,
    service_seen: Option<i64>,
}

const INPUTS: &str = "SELECT max(id) FROM desktop_study_versions WHERE study=?1
    AND kind IN ('analysis','literature','discovery','hypothesis','observation','notice')";

pub(super) fn status(conn: &Connection, study: Option<i64>) -> Result<Monitor, String> {
    let (paused, checked, error) = conn
        .query_row(
            "SELECT paused,checked,error FROM desktop_study_monitor WHERE study=?1",
            [study],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db)?
        .unwrap_or_default();
    let latest: Option<i64> = conn.query_row(INPUTS, [study], |r| r.get(0)).map_err(db)?;
    let search=conn.query_row("SELECT state FROM desktop_study_tasks WHERE study=?1 AND state IN ('queued','fetching')",[study],|r|r.get(0)).optional().map_err(db)?;
    let service_seen = conn
        .query_row(
            "SELECT last_seen FROM desktop_study_heartbeat WHERE host='service'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    Ok(Monitor {
        paused,
        pending: latest.unwrap_or(0) > checked,
        search,
        error,
        service_seen,
    })
}

pub(super) fn enqueue(
    conn: &Connection,
    project: &str,
    session: i64,
    expected: Option<(Option<i64>, i64)>,
    request: &str,
    question: &str,
) -> Result<i64, String> {
    discovery::validate(question)?;
    if Uuid::parse_str(request).is_err() {
        return Err("无效的课题请求编号。".into());
    }
    let active = selected(conn, project, session, false)?;
    if let Some((study, who, old, initial)) = conn
        .query_row(
            "SELECT study,project,session,initial FROM desktop_study_tasks WHERE request=?1",
            [request],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()
        .map_err(db)?
    {
        if who == project
            && old == session
            && Some(study) == active
            && topic(conn, project, session, study, request, initial).as_deref() == Ok(question)
        {
            return Ok(study);
        }
        return Err("此编号已绑定其他课题或检索内容。".into());
    }
    if let Some((id, revision)) = expected {
        if id != active || (id.is_none() && revision != 0) {
            return Err("课题已切换，请刷新。".into());
        }
        if let Some(id) = id {
            require_current(conn, project, session, id, revision)?;
        }
    }
    let study = match active {
        Some(id) => id,
        None => create(
            conn,
            project,
            session,
            &question.chars().take(96).collect::<String>(),
        )?,
    };
    let monitor = status(conn, Some(study))?;
    if monitor.paused {
        return Err("此课题已暂停，请先恢复。".into());
    }
    if monitor.search.is_some() {
        return Err("当前课题已有一项检索在进行。".into());
    }
    let recent: i64 = conn
        .query_row(
            "SELECT count(*) FROM desktop_study_tasks WHERE study=?1 AND created>unixepoch()-3600",
            [study],
            |r| r.get(0),
        )
        .map_err(db)?;
    if recent >= 12 {
        return Err("本课题过去一小时已提交 12 次联合检索。".into());
    }
    select(conn, project, session, study)?;
    append_to(
        conn,
        study,
        Observation {
            project,
            session,
            kind: "discovery",
            origin: request,
            title: question,
            legacy: false,
        },
        json!({"question":question,"pending":true,"summary":"已登记检索，等待来源回执。"}),
    )?;
    let initial=conn.query_row("SELECT id FROM desktop_study_versions WHERE study=?1 AND session=?2 AND kind='discovery' AND origin=?3",
        params![study,session,request],|r|r.get::<_,i64>(0)).map_err(db)?;
    conn.execute("INSERT INTO desktop_study_tasks(request,project,session,study,initial,state) VALUES(?1,?2,?3,?4,?5,'queued')",
        params![request,project,session,study,initial]).map_err(db)?;
    Ok(study)
}

pub(super) fn topic(
    conn: &Connection,
    project: &str,
    session: i64,
    study: i64,
    request: &str,
    id: i64,
) -> Result<String, String> {
    let (raw,sha):(String,String)=conn.query_row("SELECT body,digest FROM desktop_study_versions WHERE id=?1 AND project=?2 AND session=?3 AND study=?4 AND kind='discovery' AND origin=?5",
        params![id,project,session,study,request],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db)?;
    let obs = Observation {
        project,
        session,
        kind: "discovery",
        origin: request,
        title: "",
        legacy: false,
    };
    if digest(study, &obs, &raw) != sha {
        return Err("原始检索请求校验失败。".into());
    }
    let data: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let q = data["question"]
        .as_str()
        .filter(|_| data["pending"] == true)
        .ok_or("缺少检索主题。")?;
    discovery::validate(q)?;
    Ok(q.to_owned())
}

struct Search {
    request: String,
    project: String,
    study: i64,
    session: i64,
    lease: String,
    query: Option<String>,
}

fn claim(conn: &Connection) -> Result<Option<Search>, String> {
    let next = conn
        .query_row(
            "SELECT request,project,session,t.study,initial,state FROM desktop_study_tasks t
         LEFT JOIN desktop_study_monitor m USING(study)
         WHERE (state='fetching' AND expires<=unixepoch()) OR
         (state='queued' AND coalesce(m.paused,0)=0 AND
         (SELECT count(*) FROM desktop_study_tasks WHERE state='fetching')<2)
         ORDER BY created,request LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()
        .map_err(db)?;
    let Some((request, project, session, study, id, state)) = next else {
        return Ok(None);
    };
    let lease = Uuid::new_v4().to_string();
    // After an ambiguous network attempt we can only report the interruption.
    let query = if state == "queued" {
        topic(conn, &project, session, study, &request, id).ok()
    } else {
        None
    };
    conn.execute("UPDATE desktop_study_tasks SET state='fetching',lease=?1,expires=unixepoch()+210 WHERE request=?2",
        params![lease,request]).map_err(db)?;
    Ok(Some(Search {
        request,
        project,
        study,
        session,
        lease,
        query,
    }))
}

fn finish(conn: &Connection, task: &Search, result: Result<Value, String>) -> Result<bool, String> {
    let state = if result.is_ok() {
        "finished"
    } else {
        "interrupted"
    };
    if conn.execute("UPDATE desktop_study_tasks SET state=?1,lease=NULL,expires=0
        WHERE request=?2 AND lease=?3 AND state='fetching' AND expires>unixepoch() AND study=?4 AND project=?5 AND session=?6",
        params![state,task.request,task.lease,task.study,task.project,task.session]).map_err(db)?!=1{return Ok(false)}
    let title = task.query.as_deref().unwrap_or("课题检索");
    let data = result.unwrap_or_else(
        |message| json!({"question":title,"status":"interrupted","summary":message}),
    );
    append_to(
        conn,
        task.study,
        Observation {
            project: &task.project,
            session: task.session,
            kind: "discovery",
            origin: &task.request,
            title,
            legacy: false,
        },
        data,
    )?;
    Ok(true)
}

// One local study per transaction. A failed recheck does not starve other
// projects and never partially advances the cursor.
fn revise(conn: &mut Connection) -> Result<bool, String> {
    let next = conn
        .query_row(
            "SELECT s.project,s.id FROM desktop_studies s
        LEFT JOIN desktop_study_monitor m ON s.id=m.study
        WHERE coalesce(m.paused,0)=0 AND coalesce(m.retry,0)<=unixepoch()
        AND EXISTS(SELECT 1 FROM desktop_study_versions v WHERE v.study=s.id
          AND v.kind IN ('analysis','literature','discovery','hypothesis','observation','notice')
          AND v.id>coalesce(m.checked,0)) ORDER BY coalesce(m.checked,0),s.id LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((project, id)) = next else {
        return Ok(false);
    };
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let monitor = status(&tx, Some(id))?;
    if monitor.paused || !monitor.pending {
        return Ok(false);
    }
    if validation::reconcile(&tx, &project, id).is_err() {
        tx.rollback().map_err(db)?;
        conn.execute("INSERT INTO desktop_study_monitor(study,error,retry)
            SELECT id,'自动复核暂时未完成，保留上一次简报。',unixepoch()+120 FROM desktop_studies WHERE id=?1
            ON CONFLICT(study) DO UPDATE SET error=excluded.error,retry=excluded.retry",[id]).map_err(db)?;
    } else {
        let newest: i64 = tx.query_row(INPUTS, [id], |r| r.get(0)).map_err(db)?;
        tx.execute(
            "INSERT INTO desktop_study_monitor(study,checked) VALUES(?1,?2)
            ON CONFLICT(study) DO UPDATE SET checked=excluded.checked,retry=0,error=NULL",
            params![id, newest],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
    }
    Ok(true)
}

async fn dispatch(
    store: &ChatStore,
    projects: &ProjectStore,
    task: &Search,
) -> Result<Value, String> {
    let query = task
        .query
        .as_deref()
        .ok_or("检索中断或原请求无法核对，未重复发送。")?;
    projects
        .registered_name(task.project.clone())
        .await
        .map_err(|_| "项目已不可用，未发送检索。")?;
    let routes = network::load(store)
        .await
        .map_err(|_| "无法读取网络设置。")?;
    let work = network::scoped(routes, discovery::run(store, &task.project, query));
    tokio::time::timeout(Duration::from_secs(180), work)
        .await
        .map_err(|_| "达到检索时间上限，结果未完成。")?
        .map_err(|_| "联合检索未完成，无法确认来源，请检查服务设置。".into())
}

async fn step(store: &ChatStore, projects: &ProjectStore) -> Result<bool, String> {
    let (updated, job) = store
        .run(|mut conn| {
            let updated = revise(&mut conn)?;
            if !conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_study_tasks
            WHERE state='queued' OR (state='fetching' AND expires<=unixepoch()))",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(db)?
            {
                return Ok((updated, None));
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let task = claim(&tx)?;
            tx.commit().map_err(db)?;
            Ok((updated, task))
        })
        .await?;
    let Some(task) = job else { return Ok(updated) };
    let result = dispatch(store, projects, &task).await;
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            finish(&tx, &task, result)?;
            tx.commit().map_err(db)
        })
        .await?;
    Ok(true)
}

pub(crate) async fn run(
    store: ChatStore,
    projects: ProjectStore,
    service: bool,
    once: bool,
) -> Result<(), String> {
    let mut changes = store.work_changed.subscribe();
    let mut cycles = 0;
    loop {
        let process = async {
            loop {
                if service {
                    store.run(|conn|{
                        conn.execute("INSERT INTO desktop_study_heartbeat(host,last_seen) VALUES('service',unixepoch())
                            ON CONFLICT(host) DO UPDATE SET last_seen=excluded.last_seen",[]).map_err(db)?;
                        Ok(())
                    }).await?;
                }
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
            #[allow(unreachable_code)]
            Ok::<(), String>(())
        };
        let work = async {
            loop {
                cycles += 1;
                let active = step(&store, &projects).await?;
                if once && (!active || cycles >= 32) {
                    return Ok(());
                }
                if active {
                    continue;
                }
                tokio::select! {
                    _ = changes.changed() => (),
                    _ = tokio::time::sleep(Duration::from_secs(8)) => (),
                }
            }
        };
        let result = tokio::select! {r=process=>r, r=work=>r};
        if once {
            return result;
        }
        if result.is_err() {
            tokio::time::sleep(Duration::from_secs(15)).await
        }
    }
}

// This entry point never constructs the webview, grants device access or
// starts SSH jobs. Require a pre-existing desktop data directory.
pub(crate) fn headless(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<(), String> {
    let dir = PathBuf::from(args.next().ok_or("缺少本机应用数据目录。")?);
    let once = match args.next() {
        None => false,
        Some(arg) if arg == "--once" && args.next().is_none() => true,
        _ => return Err("仅支持 --study-worker <数据目录> [--once]。".into()),
    };
    if !dir.is_absolute()
        || !dir.join("conversation.sqlite3").is_file()
        || !dir.join("projects.sqlite3").is_file()
    {
        return Err("需要已有的应用数据目录绝对路径。".into());
    }
    let projects = ProjectStore::open(dir.clone())?;
    crate::research::cooldown::configure(&dir);
    let store = ChatStore::open(dir)?;
    tauri::async_runtime::block_on(run(store, projects, true, once))
}

pub(crate) fn public_topic(text: &str) -> Option<&str> {
    if joint::intent(text).is_some() {
        return None;
    }
    let text = text.trim();
    let q = text
        .strip_prefix("联合检索")
        .or_else(|| text.strip_prefix("study search "))?;
    Some(
        q.trim_start_matches(['：', ':', '，', ',', ' '])
            .trim_end_matches(['。', '.'])
            .trim(),
    )
}

pub(crate) async fn submit(
    store: &ChatStore,
    project: &str,
    session: Option<i64>,
    id: Option<&str>,
    raw: &str,
    topic: &str,
) -> Result<ChatTurn, String> {
    use crate::storage::chat::{load_snapshot, save_snapshot};
    let session = session.ok_or("课题检索缺少会话。")?;
    let request = id.ok_or("课题检索缺少请求编号。")?.to_owned();
    let (raw, question, project) = (raw.to_owned(), topic.to_owned(), project.to_owned());
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session))?;
            let (revision, mut chat) = load_snapshot(&tx)?;
            let binding = json!(["study_discovery", project, session]).to_string();
            if let Some(old) = chat.cached_review(&request, &binding, &raw)? {
                // A conversation may have moved to another study since this turn.
                let active = selected(&tx, &project, session, false)?;
                let matches: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_study_tasks WHERE request=?1 AND project=?2 AND session=?3 AND study=?4)",
                    params![request,project,session,active],|r| r.get(0)).map_err(db)?;
                if !matches {
                    return Err("原检索不属于当前课题。".into());
                }
                return Ok(old);
            }
            let id = enqueue(&tx, &project, session, None, &request, &question)?;
            let turn = chat.record_discovery(&request, binding, &raw, id);
            save_snapshot(&tx, revision, &mut chat)?;
            tx.commit().map_err(db)?;
            Ok(turn)
        })
        .await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn finish_fixture(conn: &Connection, data: Value) -> Result<(), String> {
    let task = claim(conn)?.ok_or("missing test search")?;
    if !finish(conn, &task, Ok(data))? {
        return Err("fixture completion failed".into());
    }
    Ok(())
}
