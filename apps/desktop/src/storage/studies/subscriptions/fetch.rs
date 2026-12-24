//! An "updated-by" entry points to a notice, while "update-to" on the notice
//! points back to a target. Never assign a notice to another of its targets.
use super::*;
use reqwest::Url;

fn title(row: &Value) -> String {
    let s = row["title"]
        .as_str()
        .or_else(|| row["title"][0].as_str())
        .unwrap_or_default();
    s.chars().filter(|c| !c.is_control()).take(400).collect()
}

fn normalized(raw: &str) -> Result<String, String> {
    let value = raw.strip_prefix("https://doi.org/").unwrap_or(raw);
    if !valid("doi", value) {
        return Err("响应中的 DOI 无效。".into());
    }
    Ok(value.to_ascii_lowercase())
}

fn notice(entry: &Value, doi: Option<&str>) -> Result<Notice, String> {
    let kind = match entry["type"]
        .as_str()
        .ok_or("变更类型缺失。")?
        .to_ascii_lowercase()
        .as_str()
    {
        "retraction" | "withdrawal" | "partial_retraction" => "retraction",
        "correction" | "erratum" | "corrigendum" | "addendum" => "correction",
        "expression_of_concern" | "expression-of-concern" => "concern",
        _ => "notice",
    };
    Ok(Notice {
        kind: kind.into(),
        doi: doi.map(normalized).transpose()?,
    })
}

pub(super) fn crossref(row: &Value, expected: Option<&str>) -> Result<Paper, String> {
    let doi = normalized(row["DOI"].as_str().ok_or("Crossref 缺少 DOI。")?)?;
    if expected.is_some_and(|v| !v.eq_ignore_ascii_case(&doi)) {
        return Err("Crossref 返回了其他论文。".into());
    }
    let mut notices = Vec::new();
    if let Some(value) = row.get("updated-by") {
        for entry in value.as_array().ok_or("变更通知格式无效。")? {
            if notices.len() >= 32 {
                return Err("单篇文献变更过多，请到来源核对。".into());
            }
            notices.push(notice(entry, entry["DOI"].as_str())?);
        }
    }
    notices.sort();
    notices.dedup();
    Ok(Paper {
        doi: Some(doi),
        pmid: None,
        title: title(row),
        notices,
    })
}

pub(super) fn openalex(row: &Value, expected: &str) -> Result<Paper, String> {
    let pmid = row["ids"]["pmid"]
        .as_str()
        .and_then(crate::research::pubmed::id_from_url);
    if pmid != Some(expected) {
        return Err("OpenAlex 返回的 PMID 不匹配。".into());
    }
    let doi = row["doi"].as_str().map(normalized).transpose()?;
    let mut notices = Vec::new();
    if row["is_retracted"]
        .as_bool()
        .ok_or("OpenAlex 撤稿状态缺失。")?
    {
        notices.push(Notice {
            kind: "retraction".into(),
            doi: None,
        });
    }
    Ok(Paper {
        doi,
        pmid: Some(expected.into()),
        title: title(row),
        notices,
    })
}

pub(super) fn crossref_url(kind: &str, term: &str) -> Result<Url, String> {
    let mut url =
        Url::parse("https://api.crossref.org/works").map_err(|_| "Crossref 地址无效。")?;
    match kind {
        "query" => {
            url.query_pairs_mut()
                .append_pair("query.bibliographic", term)
                .append_pair("sort", "published")
                .append_pair("order", "desc")
                .append_pair("rows", "10");
        }
        "doi" => {
            url.path_segments_mut()
                .map_err(|_| "Crossref 地址无效。")?
                .push(term);
        }
        "updates" => {
            url.query_pairs_mut()
                .append_pair("filter", &format!("updates:{term}"))
                .append_pair("rows", "32");
        }
        _ => return Err("不支持的订阅类型。".into()),
    }
    Ok(url)
}

pub(super) async fn resolve_work<F, Fut>(doi: &str, mut get: F) -> Result<Paper, String>
where
    F: FnMut(Url) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let row = get(crossref_url("doi", doi)?).await?;
    let mut paper = crossref(&row["message"], Some(doi))?;
    if paper.notices.is_empty() {
        let result = get(crossref_url("updates", doi)?).await?;
        let message = &result["message"];
        let items = message["items"]
            .as_array()
            .ok_or("Crossref 通知查询响应无效。")?;
        if message["total-results"]
            .as_u64()
            .is_some_and(|n| n > items.len() as u64)
            || items.len() > 32
        {
            return Err("该论文的变更超过单次查询上限，请到来源核对。".into());
        }
        for item in items {
            for entry in item["update-to"].as_array().ok_or("变更通知缺少目标。")? {
                let target = entry["DOI"].as_str().ok_or("变更通知缺少目标 DOI。")?;
                if normalized(target)?.eq_ignore_ascii_case(doi) {
                    paper.notices.push(notice(entry, item["DOI"].as_str())?);
                }
            }
        }
        paper.notices.sort();
        paper.notices.dedup();
    }
    Ok(paper)
}

async fn work(doi: &str) -> Result<Paper, String> {
    let client = sources::client()?;
    resolve_work(doi, |url| sources::json(client.get(url))).await
}

async fn retrieve(job: &Job) -> Result<Vec<Paper>, String> {
    match job.kind.as_str() {
        "query" => {
            let url = crossref_url("query", &job.term)?;
            let result = sources::json(sources::client()?.get(url)).await?;
            result["message"]["items"]
                .as_array()
                .ok_or("Crossref 检索响应格式无效。")?
                .iter()
                .take(10)
                .map(|v| crossref(v, None))
                .collect()
        }
        "doi" => Ok(vec![work(&job.term).await?]),
        "pmid" => {
            // Only a validated decimal PMID can be appended to the fixed host.
            let url = Url::parse(&format!(
                "https://api.openalex.org/works/pmid:{}?select=ids,title,doi,is_retracted",
                job.term
            ))
            .map_err(|_| "OpenAlex 地址无效。")?;
            let req = crate::model_credentials::services::openalex_get(&sources::client()?, url)?;
            let mut record = openalex(&sources::json(req).await?, &job.term)?;
            if let Some(doi) = record.doi.as_deref() {
                let matched = work(doi).await?;
                record.notices.extend(matched.notices);
            }
            Ok(vec![record])
        }
        _ => Err("不支持的订阅类型。".into()),
    }
}

pub(super) async fn poll(
    store: &ChatStore,
    projects: &ProjectStore,
    job: &Job,
) -> Result<Vec<Paper>, String> {
    if !valid(&job.kind, &job.term) {
        return Err("订阅标识符无效或包含敏感信息。".into());
    }
    projects
        .registered_name(job.project.clone())
        .await
        .map_err(|_| "项目不再可用。")?;
    let extensions = ExtensionPreferences::load(store).await?;
    if !extensions.enabled("crossref") || (job.kind == "pmid" && !extensions.enabled("openalex")) {
        return Err("请先启用 Crossref。PMID 订阅还需启用 OpenAlex。".into());
    }
    let settings = network::load(store).await?;
    network::scoped(settings, retrieve(job)).await
}
