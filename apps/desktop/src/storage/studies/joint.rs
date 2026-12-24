//! A projection of a single discovery request. Never infer links from chat text,
//! the last active study, a different request or an unverified archive revision.
use super::*;
use crate::research::{doi, pubmed, sources};

/// These exact follow-ups must not enqueue another public search. Keep
/// topics such as "联合检索：进度预测" on the normal explicit search path.
pub(crate) enum Intent {
    Status,
    Results,
}

pub(crate) fn intent(text: &str) -> Option<Intent> {
    let text = text
        .trim()
        .trim_end_matches(['。', '？', '?', '.', '!', '！'])
        .trim()
        .to_ascii_lowercase();
    let target = text.strip_prefix("请").unwrap_or(&text).trim();
    let target = target.strip_prefix("查看").unwrap_or(target).trim();
    let target = target
        .strip_prefix("本次")
        .or_else(|| target.strip_prefix("这次"))
        .unwrap_or(target);
    if let Some(rest) = target.strip_prefix("联合检索") {
        let rest = rest.trim();
        return match rest.strip_prefix("的").unwrap_or(rest) {
            "进度" | "状态" | "进度如何" | "进度怎么样" | "完成了吗" | "查完了吗" | "怎么样了"
            | "到哪了" | "结果出来了吗" => Some(Intent::Status),
            "结果" | "链接" | "结果链接" => Some(Intent::Results),
            _ => None,
        };
    }
    match target {
        "study search status"
        | "study search progress"
        | "joint search status"
        | "joint search progress"
        | "检索进度"
        | "检索进度如何"
        | "检索完成了吗"
        | "这批查完了吗"
        | "查完了吗"
        | "search status"
        | "search progress" => Some(Intent::Status),
        "study search links"
        | "study search results"
        | "joint search links"
        | "joint search results" => Some(Intent::Results),
        _ => None,
    }
}

#[derive(Serialize)]
pub(crate) struct Row {
    pub id: usize,
    pub title: String,
    pub urls: Vec<String>,
    pub primary: bool,
    pub counter: bool,
    pub blocked: bool,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    request: String,
    study: Option<i64>,
    pub version: Option<i64>,
    fingerprint: Option<String>,
    pub state: &'static str,
    pub summary: String,
    pub papers: Vec<Row>,
    pub datasets: Vec<Row>,
}

impl Receipt {
    fn unavailable(request: &str) -> Self {
        Self {
            request: request.into(),
            study: None,
            version: None,
            fingerprint: None,
            state: "unavailable",
            summary: "请核对项目、课题与检索编号，当前无法打开这批记录。".into(),
            papers: vec![],
            datasets: vec![],
        }
    }
    fn status(mut self, state: &'static str, summary: &str) -> Self {
        self.state = state;
        self.summary = summary.to_owned();
        self
    }
    pub fn label(&self) -> String {
        let study = self
            .study
            .map(|n| format!(" · 课题 #{n}"))
            .unwrap_or_default();
        let version = self
            .version
            .map(|n| format!(" · 归档 v{n}"))
            .unwrap_or_default();
        format!("联合检索{study}{version}\n{}", self.summary)
    }
    pub fn binding(&self, project: &str, session: i64) -> String {
        // Include the current availability of each row. A correction must
        // invalidate a stale idempotent replay even if the original is intact.
        let digest = Sha256::digest(serde_json::to_vec(self).expect("serializable receipt"));
        json!([
            "joint-links",
            project,
            session,
            self.request,
            format!("{digest:x}")
        ])
        .to_string()
    }
}

fn address(url: &str) -> Option<String> {
    if let Some(pmid) = pubmed::id_from_url(url) {
        return Some(format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"));
    }
    if let Some(id) = url.strip_prefix("https://doi.org/") {
        return doi::resolver_url(id).map(|url| url.to_string());
    }
    sources::citation_url(url).map(|url| url.to_string())
}

fn row(id: usize, item: &Value, blocked: bool) -> Row {
    let mut urls = vec![];
    if !blocked {
        for url in item["url"]
            .as_str()
            .into_iter()
            .chain(
                item["identifiers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .filter_map(address)
        {
            if !urls.iter().any(|other: &String| {
                other == &url
                    || (url.starts_with("https://doi.org/") && url.eq_ignore_ascii_case(other))
            }) {
                urls.push(url);
            }
        }
    }
    let lanes = item["lanes"].as_array();
    let counter = lanes.is_some_and(|v| v.iter().any(|k| k == "counter"));
    let primary = !counter || lanes.is_some_and(|v| v.iter().any(|k| k == "primary"));
    let title = item["title"]
        .as_str()
        .unwrap_or("无题名")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Row {
        id,
        title,
        urls,
        primary,
        counter,
        blocked,
    }
}

pub(crate) fn followup(
    c: &Connection,
    project: &str,
    session: Option<i64>,
    origin: &str,
) -> Result<(Receipt, String), String> {
    let session = report_exports::active_session(c, session)?;
    let item = read_receipt(c, project, session, origin)?;
    let binding = item.binding(project, session);
    Ok((item, binding))
}

fn read_receipt(c: &Connection, p: &str, session: i64, request: &str) -> Result<Receipt, String> {
    let mut item = Receipt::unavailable(request);
    let task:Option<(i64,i64,String)>=c.query_row(
        "SELECT study,initial,state FROM desktop_study_tasks WHERE project=?1 AND session=?2 AND request=?3",
        params![p,session,request],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))
    ).optional().map_err(db)?;
    let Some((study, initial, state)) = task else {
        return Ok(item);
    };
    if selected(c, p, session, false)? != Some(study) {
        return Ok(item);
    }
    item.study = Some(study);
    let invalid = || {
        Receipt::unavailable(request).status(
            "recheck",
            "原始请求或结果版本无法核实，请在课题工作台复核。",
        )
    };
    let Ok(topic) = worker::topic(c, p, session, study, request, initial) else {
        return Ok(invalid());
    };
    match state.as_str() {
        "queued" if worker::status(c, Some(study))?.paused => {
            return Ok(item.status("paused", "课题已暂停，可在课题工作台恢复排队。"))
        }
        "queued" => {
            return Ok(item.status(
                "queued",
                "正在排队，尚无本批次链接。可在课题工作台查看进度。",
            ))
        }
        "fetching" => {
            return Ok(item.status(
                "fetching",
                "正在联合检索，等待本批次结果。可在课题工作台查看进度。",
            ))
        }
        "finished" | "interrupted" => (),
        _ => return Ok(invalid()),
    }
    let mut query = c
        .prepare(
            "SELECT id,digest,body FROM desktop_study_versions
      WHERE project=?1 AND study=?2 AND session=?3 AND origin=?4 AND kind='discovery' AND id>?5
      ORDER BY id DESC LIMIT 2",
        )
        .map_err(db)?;
    let mut versions = query
        .query(params![p, study, session, request, initial])
        .map_err(db)?;
    let Some(v) = versions.next().map_err(db)? else {
        return Ok(invalid());
    };
    let version: i64 = v.get(0).map_err(db)?;
    let hash: String = v.get(1).map_err(db)?;
    let body: String = v.get(2).map_err(db)?;
    let obs = Observation {
        project: p,
        session,
        kind: "discovery",
        origin: request,
        title: "",
        legacy: false,
    };
    if versions.next().map_err(db)?.is_some() || digest(study, &obs, &body) != hash {
        return Ok(invalid());
    }
    let Ok(data) = serde_json::from_str::<Value>(&body) else {
        return Ok(invalid());
    };
    if secret(&data, &CredentialSnapshot::read()) || data["hidden"] == true {
        return Ok(invalid());
    }
    item.version = Some(version);
    item.fingerprint = Some(hash);
    if state == "interrupted" && data["status"] == "interrupted" {
        return Ok(item.status(
            "failed",
            data["summary"]
                .as_str()
                .unwrap_or("检索已中断，未取得完整回执。"),
        ));
    }
    if state != "finished" || data["question"] != topic {
        return Ok(invalid());
    }
    let (Some(papers), Some(datasets)) = (data["papers"].as_array(), data["datasets"].as_array())
    else {
        return Ok(invalid());
    };
    let status = match data["status"].as_str() {
        Some("partial") => "partial",
        Some("completed") => "completed",
        Some("unavailable") if !datasets.is_empty() => "partial",
        Some("unavailable") => "failed",
        _ => return Ok(invalid()),
    };
    // Source 0 represents dataset scope. Document ordinals remain stable
    // even when an individual paper has been withdrawn.
    let checks = (0..=papers.len())
        .map(|id| (study, version, Some(id)))
        .collect::<Vec<_>>();
    let allowed = validation::citable(c, p, &checks)?;
    item.papers = papers
        .iter()
        .enumerate()
        .map(|(i, v)| row(i + 1, v, !allowed[i + 1]))
        .collect();
    item.datasets = datasets
        .iter()
        .enumerate()
        .map(|(i, v)| row(i + 1, v, !allowed[0]))
        .collect();
    if !allowed.iter().any(|ok| *ok) {
        return Ok(item.status("recheck", "此归档有变更记录，请先在课题工作台核对。"));
    }
    let prefix = match status {
        "partial" => "部分返回",
        "completed" => "已完成",
        _ => "检索失败",
    };
    let summary = data["summary"].as_str().unwrap_or_default();
    Ok(item.status(status, &format!("{prefix}。{summary}")))
}

#[tauri::command]
pub(crate) async fn joint_search_receipts(
    project_path: String,
    session_id: i64,
    requests: Vec<String>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Receipt>, String> {
    if requests.len() > 10 || requests.iter().any(|id| uuid::Uuid::parse_str(id).is_err()) {
        return Err("检索请求编号或数量无效。".into());
    }
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            requests
                .iter()
                .map(|id| read_receipt(&tx, &project_path, session_id, id))
                .collect()
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1c2da01b-4eab-44bf-9c66-21f058728bb4";

    #[test]
    fn study_discovery_receipt_checks_scope_and_current_notices() {
        let db = crate::storage::test_connection();
        let first = worker::enqueue(&db, "A", 1, None, ID, "rainfall").unwrap();
        let get = || read_receipt(&db, "A", 1, ID).unwrap();
        worker::finish_fixture(&db, json!({
            "question":"rainfall","status":"completed",
            "papers":[{"identifiers":["https://doi.org/10.1234/one"]},{"identifiers":["https://doi.org/10.1234/two"]}],
            "datasets":[{"url":"https://zenodo.org/records/42"}]
        })).unwrap();
        let original = get();
        assert_eq!(original.state, "completed");
        assert_eq!(read_receipt(&db, "B", 1, ID).unwrap().state, "unavailable");
        assert_eq!(read_receipt(&db, "A", 2, ID).unwrap().state, "unavailable");
        create(&db, "A", 1, "New topic").unwrap();
        assert!(get().papers.is_empty());
        select(&db, "A", 1, first).unwrap();
        validation::apply(
            &db,
            "A",
            1,
            first,
            validation::Action::Notice {
                target: original.version.unwrap(),
                source_id: Some(1),
                state: "corrected".into(),
                source: "publisher".into(),
                reason: "changed".into(),
            },
        )
        .unwrap();
        let updated = get();
        assert!(updated.papers[0].blocked && updated.papers[0].urls.is_empty());
        assert_eq!(updated.papers[1].urls, ["https://doi.org/10.1234/two"]);
        assert_eq!(updated.datasets[0].urls, ["https://zenodo.org/records/42"]);
        assert_ne!(updated.binding("A", 1), original.binding("A", 1));
    }

    #[test]
    fn study_discovery_no_provider_returns_a_failed_receipt() {
        let db = crate::storage::test_connection();
        worker::enqueue(&db, "A", 1, None, ID, "rainfall").unwrap();
        worker::finish_fixture(&db,json!({
            "question":"rainfall","status":"unavailable","summary":"No providers","papers":[],"datasets":[]
        })).unwrap();
        let item = read_receipt(&db, "A", 1, ID).unwrap();
        assert_eq!(item.state, "failed");
        assert!(item.summary.contains("No providers"));
    }
}
