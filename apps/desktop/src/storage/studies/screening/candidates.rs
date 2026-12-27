//! Rebuild the same batch from pinned observations. No network lookup or title
//! matching. Joining on a DOI, PMID or repository identity keeps every locator.
use super::*;
use crate::research::{doi, pubmed, sources};

struct Snapshot {
    version: i64,
    digest: String,
    kind: String,
    created: String,
    data: Value,
}

impl Snapshot {
    fn items(&self) -> &[Value] {
        let d = &self.data;
        let array = if self.kind == "discovery" {
            d["papers"].as_array()
        } else {
            d["sources"]
                .as_array()
                .filter(|s| !s.is_empty())
                .or_else(|| d["evidence"]["sources"].as_array())
        };
        array.map(Vec::as_slice).unwrap_or_default()
    }

    fn read(c: &Connection, p: &str, study: i64, id: i64) -> Result<Self, String> {
        let (kind, origin, session, hash, created, body): (
            String,
            String,
            i64,
            String,
            String,
            String,
        ) = c
            .query_row(
                "SELECT kind,origin,session,digest,created,body FROM desktop_study_versions
            WHERE project=?1 AND study=?2 AND id=?3 AND kind IN ('discovery','literature')",
                params![p, study, id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .map_err(db)?;
        let obs = Observation {
            project: p,
            kind: &kind,
            origin: &origin,
            session,
            title: "",
            legacy: false,
        };
        if digest(study, &obs, &body) != hash {
            return Err(format!("档案 v{id} 摘要不符。"));
        }
        let data: Value = serde_json::from_str(&body).map_err(|_| "文献档案格式错误。")?;
        if secret(&data, &CredentialSnapshot::read())
            || data["hidden"] == true
            || data["pending"] == true
        {
            return Err(format!("档案 v{id} 尚未完成或无法读取。"));
        }
        Ok(Self {
            version: id,
            digest: hash,
            kind,
            created,
            data,
        })
    }

    fn entries(&self) -> Result<Vec<Entry>, String> {
        let joint = self.kind == "discovery";
        let d = &self.data;
        let mut result = vec![];
        let mut ids = HashSet::new();
        for (i, item) in self.items().iter().enumerate() {
            let id = if joint {
                i + 1
            } else {
                item["id"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .filter(|n| *n > 0)
                    .ok_or("文献缺少编号。")?
            };
            if !ids.insert(id) {
                return Err("来源编号重复，无法绑定原文。".into());
            }
            let mut links = BTreeSet::new();
            for v in item[if joint { "identifiers" } else { "urls" }]
                .as_array()
                .into_iter()
                .flatten()
                .chain([&item["url"]])
            {
                if let Some(url) = v.as_str().and_then(link) {
                    links.insert(url);
                }
            }
            let mut sources = vec![];
            let mut internal = None;
            if joint {
                for (pos, entry) in item["sources"].as_array().into_iter().flatten().enumerate() {
                    let passage = &entry["abstract"];
                    let database = entry["database"].as_str().unwrap_or("联合检索");
                    let lane = entry["lane"].as_str().unwrap_or_default();
                    sources.push(self.source(
                        format!("{id}.{}", pos + 1),
                        format!("{database} · {lane}"),
                        passage,
                        "abstract",
                    ));
                }
            } else {
                let mut matched = d["evidence"]["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|s| s["id"] == id);
                let evidence = matched.next().unwrap_or(&Value::Null);
                if matched.next().is_some() {
                    return Err("同一来源有多个阅读回执，请核对档案。".into());
                }
                let wisp = &evidence["wisp_study"];
                if let (Some(library), Some(paper)) =
                    (wisp["library_id"].as_str(), wisp["paper_id"].as_str())
                {
                    internal = Some(format!("wisp:{}", json!([library, paper])));
                }
                for r in d["pubmed_bibliography"]["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|s| s["id"] == id)
                    .chain(
                        std::iter::once(&d["pubmed_read"])
                            .filter(|s| s["source_id"] == id || self.items().len() == 1),
                    )
                {
                    if let Some(pmid) = r["pmid"]
                        .as_str()
                        .filter(|id| kagent_core::agent::research_loop::valid_pmid(id))
                    {
                        links.insert(format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"));
                    }
                }
                let provider = if internal.is_some() {
                    "WispStudy"
                } else if links.iter().any(|u| pubmed::id_from_url(u).is_some()) {
                    "PubMed"
                } else {
                    "文献回执"
                };
                let level = match evidence["level"].as_str() {
                    Some("fulltext_excerpt") => "full_text",
                    Some("abstract") => "abstract",
                    _ => "bibliography",
                };
                sources.push(self.source(id.to_string(), provider.into(), evidence, level));
            }
            if sources.is_empty() {
                sources.push(self.source(
                    id.to_string(),
                    "题录".into(),
                    &Value::Null,
                    "bibliography",
                ))
            }
            let title = item["title"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("未提供题名")
                .to_string();
            let mut identities = links.clone();
            identities.extend(internal);
            if identities.is_empty() {
                identities.insert(format!("archive:{}:{id}", self.digest));
            }
            let key = identities
                .iter()
                .find(|s| s.starts_with("https://doi.org/"))
                .or_else(|| identities.first())
                .unwrap();
            let paper = Paper {
                id: format!("{:x}", Sha256::digest(key)),
                title,
                urls: links.into_iter().collect(),
                sources,
                zotero_key: None,
            };
            result.push(Entry {
                profile: identity::Profile::from(item),
                paper,
                identities,
                source_id: id,
            });
        }
        Ok(result)
    }

    fn source(&self, locator: String, database: String, item: &Value, level: &str) -> Source {
        let text = if level == "bibliography" {
            ""
        } else {
            item["text"].as_str().unwrap_or_default()
        };
        let page = item["page"]
            .as_u64()
            .or_else(|| item["wisp_study"]["page"].as_u64())
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p > 0);
        Source {
            blocked: false,
            version: self.version,
            digest: self.digest.clone(),
            locator,
            database,
            level: if text.trim().is_empty() {
                "bibliography"
            } else {
                level
            }
            .into(),
            text: text.into(),
            page,
        }
    }
}

fn link(raw: &str) -> Option<String> {
    if let Some(pmid) = pubmed::id_from_url(raw) {
        return Some(format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"));
    }
    if let Some(id) = raw.strip_prefix("https://doi.org/") {
        doi::resolver_url(id)?;
        return Some(format!("https://doi.org/{}", id.to_ascii_lowercase()));
    }
    sources::citation_url(raw).map(|u| u.to_string())
}

struct Entry {
    profile: identity::Profile,
    paper: Paper,
    identities: BTreeSet<String>,
    source_id: usize,
}

/// Preserve the identifier set of the selected receipt before a later
/// screening round can connect it to other versions of the same paper.
pub(super) fn audit_snapshot(
    c: &Connection,
    p: &str,
    study: i64,
    id: i64,
) -> Result<(String, Vec<Paper>), String> {
    let snapshot = Snapshot::read(c, p, study, id)?;
    let entries = snapshot.entries()?;
    if entries.is_empty() {
        return Err("检索回执中没有可核验的记录。".into());
    }
    Ok((
        snapshot.digest,
        entries.into_iter().map(|e| e.paper).collect(),
    ))
}

pub(super) fn snapshots(c: &Connection, p: &str, study: i64) -> Result<Vec<Value>, String> {
    let mut stmt=c.prepare("SELECT id FROM desktop_study_versions v WHERE v.project=?1 AND v.study=?2
        AND kind IN ('literature','discovery') AND NOT EXISTS(SELECT 1 FROM desktop_study_versions n
        WHERE n.project=v.project AND n.study=v.study AND n.session=v.session AND n.kind=v.kind AND n.origin=v.origin AND n.id>v.id)
        ORDER BY id DESC LIMIT 250").map_err(db)?;
    let ids = stmt
        .query_map(params![p, study], |r| r.get::<_, i64>(0))
        .map_err(db)?;
    let mut result = vec![];
    for id in ids {
        let Ok(s) = Snapshot::read(c, p, study, id.map_err(db)?) else {
            continue;
        };
        let count = s.items().len();
        if count > 0 {
            result.push(json!({"version":s.version,"kind":s.kind,"digest":s.digest,"created":s.created,
                "question":s.data["question"].as_str().unwrap_or("文献").chars().take(180).collect::<String>(),"count":count}));
        }
    }
    Ok(result)
}

pub(super) fn pin(c: &Connection, p: &str, study: i64, version: i64) -> Result<String, String> {
    let s = Snapshot::read(c, p, study, version)?;
    if s.items().is_empty() {
        return Err("没有可筛选的论文。".into());
    }
    Ok(s.digest)
}

fn suggestion(round: &Round, paper: &Paper, blocked: bool) -> (Decision, String, String) {
    if blocked {
        return (
            Decision::Review,
            "来源已变更或标识存在冲突。".into(),
            String::new(),
        );
    }
    let mut matches = vec![];
    for s in &paper.sources {
        if s.text.is_empty() || s.blocked {
            continue;
        }
        let body = format!("{}\n{}", paper.title, s.text).to_lowercase();
        let excluded = round
            .exclude
            .lines()
            .find(|t| body.contains(&t.to_lowercase()));
        let missing = round
            .include
            .lines()
            .find(|t| !body.contains(&t.to_lowercase()));
        let (decision, reason) = if let Some(term) = excluded {
            (Decision::Exclude, format!("命中排除词「{term}」。"))
        } else if let Some(term) = missing {
            (
                Decision::Review,
                format!("现有文本未见「{term}」，请核对原文。"),
            )
        } else {
            (Decision::Include, "匹配全部纳入词，未见排除词。".into())
        };
        let term = excluded.unwrap_or_else(|| round.include.lines().next().unwrap_or_default());
        let quote = s
            .text
            .split_inclusive(['。', '！', '？', '\n', ';'])
            .find(|v| v.to_lowercase().contains(&term.to_lowercase()))
            .unwrap_or(&s.text);
        matches.push((
            decision,
            format!("v{} [{}] {reason}", s.version, s.locator),
            quote.trim().chars().take(160).collect(),
        ));
    }
    let Some(first) = matches.first() else {
        return (
            Decision::Review,
            "只有题录，缺少可核对的摘要或原文。".into(),
            String::new(),
        );
    };
    if matches.iter().any(|v| v.0 != first.0) {
        return (
            Decision::Review,
            "不同来源的匹配结果有冲突，请逐份核对。".into(),
            String::new(),
        );
    }
    first.clone()
}

pub(super) fn rows(c: &Connection, p: &str, round: &Round) -> Result<Vec<Row>, String> {
    let mut entries = vec![];
    for pin in &round.pins {
        let s = Snapshot::read(c, p, round.study, pin.version)?;
        if pin.digest != s.digest {
            return Err("检索快照已改变，不能沿用旧决定。".into());
        }
        entries.extend(s.entries()?);
    }
    let keys = entries
        .iter()
        .map(|e| (round.study, e.paper.sources[0].version, Some(e.source_id)))
        .collect::<Vec<_>>();
    let allowed = validation::citable(c, p, &keys)?;
    // Each identifier indexes a single group. A bridge can join two
    // existing groups, but it must never reassign a previous human decision.
    let mut groups = std::collections::BTreeMap::<usize, Paper>::new();
    let mut profiles = HashMap::new();
    let mut owners = HashMap::<String, usize>::new();
    for (n, (entry, eligible)) in entries.into_iter().zip(allowed).enumerate() {
        let mut paper = entry.paper;
        for source in &mut paper.sources {
            source.blocked = !eligible;
        }
        let hits: BTreeSet<_> = entry
            .identities
            .iter()
            .filter_map(|id| owners.get(id).copied())
            .collect();
        let Some(&first) = hits.first() else {
            profiles.insert(n, entry.profile);
            for id in entry.identities {
                owners.insert(id, n);
            }
            groups.insert(n, paper);
            continue;
        };
        for id in entry.identities {
            owners.insert(id, first);
        }
        let mut joined = groups.remove(&first).ok_or("来源索引失效。")?;
        for other in hits.into_iter().skip(1) {
            let linked = groups.remove(&other).ok_or("文献关联缺失。")?;
            for index in owners.values_mut() {
                if *index == other {
                    *index = first;
                }
            }
            joined.urls.extend(linked.urls);
            joined.sources.extend(linked.sources);
        }
        joined.urls.extend(paper.urls);
        joined.sources.extend(paper.sources);
        groups.insert(first, joined);
    }
    if groups.len() > 2000 {
        return Err("本轮超过 2000 篇，请缩小筛选范围。".into());
    }
    let mut result = vec![];
    let mut index = HashMap::new();
    for (n, mut paper) in groups {
        paper.urls.sort();
        paper.urls.dedup();
        paper.sources.sort_by_key(|s| s.version);
        index.insert(paper.id.clone(), result.len());
        let blocked = paper.sources.iter().all(|s| s.blocked)
            || [
                "https://doi.org/",
                "https://pubmed.ncbi.nlm.nih.gov/",
                "https://openalex.org/",
            ]
            .iter()
            .any(|prefix| paper.urls.iter().filter(|u| u.starts_with(prefix)).count() > 1);
        let (suggestion, reason, quote) = suggestion(round, &paper, blocked);
        result.push(Row {
            review: None,
            profile: profiles.remove(&n).unwrap_or_default(),
            paper,
            blocked,
            suggestion,
            reason,
            quote,
            decision: Decision::Pending,
            history: vec![],
        });
    }
    round.histories(c, &mut result, &index)?;
    reviews::decorate(round, &mut result);
    for (id, key) in &round.zotero {
        let Some(&i) = index.get(id) else {
            return Err("新标识将合并已映射论文，请先解绑对应引文键或另建一轮。".into());
        };
        if !zotero::valid_key(key) {
            return Err("本轮保存的引文键格式无效。".into());
        }
        result[i].paper.zotero_key = Some(key.clone());
    }
    Ok(result)
}
