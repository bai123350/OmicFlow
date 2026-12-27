//! The bibliography key is independent from a citation's paragraph position
//! and from the page of the immutable source supporting that occurrence.
use super::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Anchor {
    pub citation: usize,
    paragraph: String,
    line: usize,
    offset: usize,
    context: String,
    pub page: u32,
    quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bounds: Option<[u32; 4]>,
}

pub(super) fn positions(s: &Section) -> Result<Vec<(usize, &Anchor)>, String> {
    if s.anchors.is_empty() {
        return Ok(vec![]);
    }
    let error = "引用位置已变化或不明确，请手动重选对应正文和页码。";
    if s.anchors.len() > 200 || s.text.len() > 2 * 1024 * 1024 {
        return Err("章节引用或正文过长。".into());
    }
    let mut lines = HashMap::new();
    let mut ids = HashMap::new();
    let mut positions = vec![];
    let mut start = 0;
    let paragraphs = s
        .text
        .split('\n')
        .map(|line| {
            let position = start;
            start += line.len() + 1;
            (position, line)
        })
        .collect::<Vec<_>>();
    for a in &s.anchors {
        let (pos, line) = paragraphs.get(a.line).ok_or(error)?;
        if s.citations
            .get(a.citation)
            .is_none_or(|source| source.kind != "literature")
            || a.paragraph.is_empty()
            || a.paragraph.len() > 64
            || !a
                .paragraph
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || lines
                .insert(a.line, &a.paragraph)
                .is_some_and(|prev| prev != &a.paragraph)
            || ids
                .insert(&a.paragraph, a.line)
                .is_some_and(|prev| prev != a.line)
            || a.page == 0
            || a.page > 100000
            || a.context.trim().is_empty()
            || a.context.chars().count() > 1000
            || a.quote.trim().is_empty()
            || a.quote.chars().count() > 1600
            || a.bounds
                .is_some_and(|[x, y, r, b]| x >= r || y >= b || r > 1_000_000 || b > 1_000_000)
        {
            return Err(error.into());
        }
        let (at, _) = line.char_indices().nth(a.offset).ok_or(error)?;
        if !line[at..].starts_with(&a.context) {
            return Err(error.into());
        }
        positions.push((pos + at + a.context.len(), a));
    }
    positions.sort_by_key(|(end, _)| *end);
    Ok(positions)
}

fn doi(r: &Source) -> Option<&str> {
    r.url
        .strip_prefix("https://doi.org/")
        .filter(|id| crate::research::doi::resolver_url(id).is_some())
}

pub(super) fn key(r: &Source, verified: bool) -> String {
    if verified && r.kind == "literature" {
        if let Some(id) = doi(r) {
            return format!("doi:{}", id.to_ascii_lowercase());
        }
        if let Some(id) = crate::research::pubmed::id_from_url(&r.url) {
            return format!("pmid:{id}");
        }
    }
    hash(&json!(r).to_string())
}

type Catalog = BTreeMap<String, Value>;
fn slot(r: &Source) -> String {
    format!("{}/{}", r.version, r.locator)
}

// Only use rows already resolved by read_sources and validation::citable.
// Never look up an arbitrary user-supplied locator directly.
pub(super) fn catalog(c: &Connection, p: &str, resolved: &[Source]) -> Result<Catalog, String> {
    let mut result = Catalog::new();
    let mut versions = BTreeMap::<_, Vec<_>>::new();
    for r in resolved.iter().filter(|r| r.kind == "literature") {
        versions.entry(r.version).or_default().push(r);
    }
    let mut query=c.prepare("SELECT body FROM desktop_study_versions WHERE project=?1 AND id=?2 AND digest=?3 AND kind='literature'").map_err(db)?;
    for (version, sources) in versions {
        let raw: String = query
            .query_row(params![p, version, sources[0].digest], |r| r.get(0))
            .map_err(db)?;
        let data: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let evidence = &data["evidence"]["sources"];
        let items = if data["sources"].is_array() {
            &data["sources"]
        } else {
            evidence
        };
        for r in sources {
            let Some(id) = r.locator.parse::<u64>().ok() else {
                continue;
            };
            let Some(item) = items
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .find_map(|(i, v)| (v["id"].as_u64().unwrap_or(i as u64 + 1) == id).then_some(v))
            else {
                continue;
            };
            let mut matches = evidence
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["id"] == id);
            let mut loc = matches.next().unwrap_or(&Value::Null);
            if matches.next().is_some() {
                loc = &Value::Null;
            }
            let text = loc["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(4096)
                .collect::<String>();
            let page = loc["page"]
                .as_u64()
                .or_else(|| loc["wisp_study"]["page"].as_u64())
                .filter(|&n| n > 0);
            let meta = [item, &item["bibliography"], &loc["bibliography"]];
            let authors: Vec<_> = meta
                .iter()
                .find_map(|m| m["authors"].as_array())
                .into_iter()
                .flatten()
                .take(128)
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty() && s.len() <= 300)
                .collect();
            let year = meta
                .iter()
                .flat_map(|v| [&v["year"], &v["publication_year"]])
                .filter_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .find(|y| (1000..=9999).contains(y));
            let bounds = loc["bounds"].as_array().filter(|v| {
                v.len() == 4 && v.iter().all(|n| n.as_u64().is_some_and(|n| n <= 1_000_000))
            });
            result.insert(
                slot(r),
                json!({"text":text,"page":page,"authors":authors,"year":year,"bounds":bounds}),
            );
        }
    }
    Ok(result)
}

pub(super) fn submission(
    draft: &Draft,
    revision: i64,
    resolved: &[Source],
    catalog: &Catalog,
) -> Result<(String, String), String> {
    let verified: HashSet<_> = resolved.iter().collect();
    let mut items = BTreeMap::new();
    let mut report=format!("# 稿件 v{revision} · 引用定位与待核清单\n\n页码与原句由作者选择。档案匹配只确认文本和页码，不判断论证是否成立。\n");
    for (i, s) in draft.sections.iter().enumerate() {
        report.push_str(&format!("\n## {}. {}\n", i + 1, plain(&s.heading)));
        for (n, r) in s
            .citations
            .iter()
            .enumerate()
            .filter(|(_, r)| r.kind != "analysis")
        {
            let cited = verified.contains(r);
            let id = screening::export::key(&key(r, cited));
            report.push_str(&format!("\n- {id} · {}", plain(&r.label)));
            let meta = catalog.get(&slot(r)).filter(|_| cited);
            if let Some(m) = meta {
                let mut item = json!({"id":id,"type":"article","title":r.label});
                if let Some(doi) = doi(r) {
                    item["DOI"] = json!(doi);
                }
                if let Some(pmid) = crate::research::pubmed::id_from_url(&r.url) {
                    item["PMID"] = json!(pmid);
                }
                if let Some(authors) = m["authors"].as_array().filter(|v| !v.is_empty()) {
                    item["author"] = json!(authors
                        .iter()
                        .map(|name| json!({"literal":name}))
                        .collect::<Vec<_>>());
                } else {
                    report.push_str(&format!("\n- {id} 待核 · 缺少作者"));
                }
                if let Some(year) = m["year"].as_u64() {
                    item["issued"] = json!({"date-parts":[[year]]});
                } else {
                    report.push_str(&format!("\n- {id} 待核 · 缺少年份"));
                }
                if screening::export::private(&r.label)
                    || m["authors"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(screening::export::private)
                {
                    report.push_str(&format!("\n- {id} 待核 · 书目含本地路径，已忽略"));
                } else {
                    items.entry(id.clone()).or_insert(item);
                }
            } else {
                report.push_str(&format!(
                    "\n- {} 待核 · 手工录入或档案失效，未加入 CSL",
                    plain(&r.label)
                ));
            }
            for a in s.anchors.iter().filter(|a| a.citation == n) {
                let exact = meta.is_some_and(|m| {
                    m["page"] == a.page
                        && m["text"]
                            .as_str()
                            .is_some_and(|text| text.contains(&a.quote))
                        && a.bounds.is_none_or(|b| m["bounds"] == json!(b))
                });
                let status = if exact {
                    "摘录匹配"
                } else {
                    "待核 · 人工定位，未匹配档案页码或引句"
                };
                let bounds = a.bounds.map(|b| format!(" · {:?}", b)).unwrap_or_default();
                report.push_str(&format!("\n- {id} · {status} · 段落 {} +{}「{}」→ v{} [{}] SHA-256 {} · 第 {} 页{}「{}」",
                    a.paragraph,a.offset,plain(&a.context),r.version,plain(&r.locator),plain(&r.digest),a.page,bounds,plain(&a.quote)));
            }
            if !s.anchors.iter().any(|a| a.citation == n) {
                report.push_str(&format!("\n- {id} 待核 · 仅章节引用，未定位到句子"));
            }
        }
        report.push('\n');
    }
    let csl = serde_json::to_string_pretty(&items.into_values().collect::<Vec<_>>())
        .map_err(|e| e.to_string())?;
    if csl.len() + report.len() > 8 * 1024 * 1024
        || secret(&json!([csl, report]), &CredentialSnapshot::read())
    {
        return Err("投稿附件超过 8 MiB 或涉及凭据。".into());
    }
    Ok((csl, report))
}
