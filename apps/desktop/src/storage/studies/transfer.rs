//! An offline exchange format, not a clone of the application database.
//! Imported records never grant capabilities or become verified observations.
use super::*;
use manuscripts::hash;
mod artifacts;
mod snapshots;
#[cfg(test)]
mod tests;

const LIMIT: usize = 12 * 1024 * 1024;
const FORMAT: &str = "omicflow-project-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    revision: i64,
    digest: String,
    reviewer: String,
    decision: String,
    reason: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Paper {
    revision: i64,
    created: String,
    digest: String,
    draft: manuscripts::Draft,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    kind: String,
    title: String,
    content: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    format: String,
    papers: Vec<Paper>,
    records: Vec<Record>,
    reviews: Vec<Review>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<artifacts::Item>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    digest: String,
    payload: Payload,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Project,
    Manuscript,
    Reviews,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read,
    Inventory,
    Export {
        mode: Mode,
        notebooks: bool,
        attachments: Vec<Record>,
    },
    Inspect {
        file: String,
    },
    Import {
        file: String,
        digest: String,
    },
    Review {
        review: Review,
    },
    Extract {
        digest: String,
    },
}

fn ensure(c: &Connection) -> Result<(), String> {
    manuscripts::ensure(c)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_transfer_items(
        project TEXT NOT NULL, kind TEXT NOT NULL, digest TEXT NOT NULL, body TEXT NOT NULL,
        PRIMARY KEY(project,kind,digest))",
    )
    .map_err(db)
}

fn encode<T: Serialize>(data: &T) -> Result<String, String> {
    let text = serde_json::to_string(data).map_err(|e| e.to_string())?;
    if text.len() > LIMIT {
        return Err("移交内容超过 12 MiB，请减少附件或选择仅导出稿件。".into());
    }
    Ok(text)
}

fn safe<T: Serialize>(data: &T) -> Result<(), String> {
    let value = serde_json::to_value(data).map_err(|e| e.to_string())?;
    if secret(&value, &CredentialSnapshot::read()) {
        return Err("内容包含已配置的模型密钥，已停止移交。".into());
    }
    Ok(())
}

fn put(c: &Connection, p: &str, kind: &str, data: &impl Serialize) -> Result<(), String> {
    safe(data)?;
    let body = encode(data)?;
    c.execute("INSERT OR IGNORE INTO desktop_transfer_items(project,kind,digest,body) VALUES(?1,?2,?3,?4)",
        params![p,kind,hash(&body),body]).map_err(db)?;
    Ok(())
}

fn items<T: serde::de::DeserializeOwned + Serialize>(
    c: &Connection,
    p: &str,
    kind: &str,
) -> Result<Vec<T>, String> {
    let mut query=c.prepare("SELECT digest,body FROM desktop_transfer_items WHERE project=?1 AND kind=?2 ORDER BY rowid").map_err(db)?;
    let mut rows = query.query(params![p, kind]).map_err(db)?;
    let mut bytes = 0;
    let mut result = vec![];
    while let Some(row) = rows.next().map_err(db)? {
        let fingerprint: String = row.get(0).map_err(db)?;
        let body: String = row.get(1).map_err(db)?;
        bytes += body.len();
        if bytes > LIMIT || result.len() >= 2000 {
            return Err("本项目的移交资料已达上限。".into());
        }
        if hash(&body) != fingerprint {
            return Err("移交资料摘要异常。".into());
        }
        result.push(serde_json::from_str(&body).map_err(|_| "移交记录格式错误。")?);
    }
    safe(&result)?;
    Ok(result)
}
fn records(c: &Connection, p: &str) -> Result<Vec<Record>, String> {
    items(c, p, "record")
}
fn reviews(c: &Connection, p: &str) -> Result<Vec<Review>, String> {
    items(c, p, "review")
}

fn short(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}

impl Review {
    fn validate(&self) -> Result<(), String> {
        if self.revision < 1
            || self.digest.len() != 64
            || !short(&self.reviewer)
            || self.reason.trim().is_empty()
            || self.reason.len() > 12000
            || !matches!(self.decision.as_str(), "accept" | "revise" | "reject")
        {
            return Err("请填写复核人、判断和理由。".into());
        }
        Ok(())
    }
}

fn add_review(c: &Connection, p: &str, r: &Review) -> Result<(), String> {
    r.validate()?;
    if manuscripts::load(c, p, r.revision)
        .map_err(|_| "请先导入对应稿件。")?
        .1
        != r.digest
    {
        return Err("复核意见与本机稿件摘要不符。".into());
    }
    put(c, p, "review", r)
}

impl Payload {
    fn inventory(&self) -> Result<Vec<artifacts::Item>, String> {
        artifacts::manifest(
            &self.records,
            self.papers.iter().map(|p| (p.revision, &p.draft)),
        )
    }

    fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT
            || self.records.len() > 2000
            || self.reviews.len() > 2000
            || (self.papers.is_empty() && self.records.is_empty() && self.reviews.is_empty())
        {
            return Err("项目包格式或数量不符，或没有可移交的内容。".into());
        }
        for (idx, paper) in self.papers.iter().enumerate() {
            if paper.revision != idx as i64 + 1
                || !short(&paper.created)
                || hash(&paper.draft.encode()?) != paper.digest
            {
                return Err("稿件版本不连续或摘要不符。".into());
            }
        }
        for item in &self.records {
            if !matches!(
                item.kind.as_str(),
                "notebook" | "journal" | "study" | "protocol" | "attachment" | "artifact"
            ) || !short(&item.title)
                || item.content.contains('\0')
            {
                return Err("包内资料类型或标题不合法。".into());
            }
        }
        for review in &self.reviews {
            review.validate()?
        }
        // Legacy v1 packages had no manifest and could not contain binaries.
        // Never allow an embedded original to disappear from the preview.
        let expected = self.inventory()?;
        let legacy =
            self.artifacts.is_empty() && !self.records.iter().any(|r| r.kind == "artifact");
        if !legacy && expected != self.artifacts {
            return Err("产物清单与稿件或分析回执不符。".into());
        }
        safe(self)
    }
}

fn inspect(file: &str) -> Result<Bundle, String> {
    if file.len() > LIMIT {
        return Err("项目包超过 12 MiB。".into());
    }
    let bundle: Bundle = serde_json::from_str(file).map_err(|_| "无法读取 OmicFlow 项目包。")?;
    if hash(&encode(&bundle.payload)?) != bundle.digest {
        // Diagnose an altered embedded file before reporting the outer checksum.
        artifacts::verify_files(&bundle.payload.records, &bundle.payload.artifacts)?;
        return Err("项目包摘要不符，已取消导入。".into());
    }
    bundle.payload.validate()?;
    Ok(bundle)
}

fn pack(
    c: &Connection,
    p: &str,
    session: i64,
    notebooks: bool,
    mode: Mode,
    mut attachments: Vec<Record>,
) -> Result<Bundle, String> {
    let mut payload = Payload {
        format: FORMAT.into(),
        papers: vec![],
        records: vec![],
        reviews: reviews(c, p)?,
        artifacts: vec![],
    };
    if mode != Mode::Reviews {
        let mut size = 0;
        for revision in 1..=manuscripts::latest(c, p)? {
            let (draft, digest, created) = manuscripts::load(c, p, revision)?;
            size += draft.encode()?.len();
            if size > LIMIT {
                return Err("稿件历史超过移交包上限。".into());
            }
            payload.papers.push(Paper {
                revision,
                digest,
                created,
                draft,
            });
        }
    }
    if mode == Mode::Project {
        if attachments.len() > 32
            || attachments.iter().map(|a| a.content.len()).sum::<usize>() > LIMIT
            || attachments.iter().any(|r| match r.kind.as_str() {
                "attachment" => r.content.len() > 1024 * 1024,
                "artifact" => false,
                _ => true,
            })
        {
            return Err("最多添加 32 份附件，文本每份限 1 MiB，合计限 12 MiB。".into());
        }
        payload.records = snapshots::collect(c, p, session, notebooks)?;
        payload.records.append(&mut attachments);
    }
    payload.artifacts = payload.inventory()?;
    payload.validate()?;
    Ok(Bundle {
        digest: hash(&encode(&payload)?),
        payload,
    })
}

fn restore(c: &Connection, p: &str, payload: &Payload) -> Result<(), String> {
    let last = manuscripts::latest(c, p)?;
    for paper in &payload.papers {
        if last == 0 {
            c.execute("INSERT INTO desktop_manuscripts(project,revision,created,digest,body) VALUES(?1,?2,?3,?4,?5)",
                params![p,paper.revision,paper.created,paper.digest,paper.draft.encode()?]).map_err(db)?;
        } else if paper.revision > last
            || manuscripts::load(c, p, paper.revision)?.1 != paper.digest
        {
            return Err("当前项目已有不同的稿件，请在新项目中恢复。".into());
        }
    }
    for review in &payload.reviews {
        add_review(c, p, review)?
    }
    for record in &payload.records {
        put(c, p, "record", record)?
    }
    Ok(())
}

fn view(c: &Connection, p: &str) -> Result<Value, String> {
    let mut papers = vec![];
    let mut history = vec![];
    for revision in (1..=manuscripts::latest(c, p)?).rev() {
        let (draft, digest, _) = manuscripts::load(c, p, revision)?;
        papers.push(json!({"revision":revision,"digest":digest,"title":draft.title}));
        history.push((revision, draft));
    }
    let mut list = vec![];
    let stored = records(c, p)?;
    let artifacts = artifacts::manifest(&stored, history.iter().map(|(n, d)| (*n, d)))?;
    for record in stored {
        let mut row = json!(record);
        row["digest"] = json!(hash(&encode(&record)?));
        list.push(row);
    }
    Ok(json!({"papers":papers,"records":list,"reviews":reviews(c,p)?,"artifacts":artifacts}))
}

enum ResultData {
    View(Value),
    File(String, bool),
}

fn execute(c: &Connection, p: &str, session: i64, request: Request) -> Result<ResultData, String> {
    ensure(c)?;
    match request {
        Request::Read => (),
        Request::Inventory => {
            let bundle = pack(c, p, session, false, Mode::Project, vec![])?;
            return Ok(ResultData::View(json!(bundle.payload.artifacts)));
        }
        Request::Review { review } => add_review(c, p, &review)?,
        Request::Export {
            mode,
            notebooks,
            attachments,
        } => {
            let file = encode(&pack(c, p, session, notebooks, mode, attachments)?)?;
            return Ok(ResultData::File(file, false));
        }
        Request::Extract { digest } => {
            let item = records(c, p)?
                .into_iter()
                .filter(|record| record.kind != "artifact")
                .find(|record| encode(record).is_ok_and(|body| hash(&body) == digest))
                .ok_or("找不到该移交资料。")?;
            return Ok(ResultData::File(item.content, true));
        }
        Request::Inspect { file } => {
            let bundle = inspect(&file)?;
            let data = bundle.payload;
            // Reconstruct legacy references for display only. The digest is
            // still checked against the original payload on import.
            let inventory = if data.artifacts.is_empty() {
                data.inventory()?
            } else {
                data.artifacts
            };
            return Ok(ResultData::View(
                json!({"digest":bundle.digest,"papers":data.papers.len(),"artifacts":inventory,
                "title":data.papers.last().map(|paper|&paper.draft.title),
                "reviews":data.reviews.len(),"records":data.records.len(),
                "names":data.records.iter().take(12).map(|r|&r.title).collect::<Vec<_>>() }),
            ));
        }
        Request::Import { file, digest } => {
            let bundle = inspect(&file)?;
            if digest != bundle.digest {
                return Err("预览后文件已经变化。".into());
            }
            restore(c, p, &bundle.payload)?;
        }
    }
    Ok(ResultData::View(view(c, p)?))
}

#[tauri::command]
pub(crate) async fn project_transfer(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let project = project_path.clone();
    let data = store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            let result = execute(&tx, &project, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await?;
    match data {
        ResultData::View(data) => Ok(data),
        ResultData::File(content, attachment) => {
            let path = projects
                .deliver_transfer(project_path, content, attachment)
                .await?;
            Ok(json!({"path":path}))
        }
    }
}
