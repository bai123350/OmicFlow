//! Round-scoped, opt-in citation-key aliases. No Zotero library paths or
//! attachments cross the IPC boundary. Preview and commit share all checks.
use super::*;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    key: String,
    doi: String,
    pmid: String,
}

#[derive(Serialize)]
pub(super) struct Match {
    status: &'static str,
    id: Option<String>,
}

pub(super) fn valid_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    key.len() <= 128
        && key.chars().next().is_some_and(char::is_alphanumeric)
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || ".:_+-".contains(c))
        && !lower
            .strip_prefix("omicflow")
            .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn doi_url(doi: &str) -> Option<String> {
    let raw = doi.strip_prefix("https://doi.org/").unwrap_or(doi);
    crate::research::doi::resolver_url(raw)?;
    (!raw.contains(['?', '#'])).then(|| format!("https://doi.org/{}", raw.to_ascii_lowercase()))
}

const DOI: &str = "https://doi.org/";
const PMID: &str = "https://pubmed.ncbi.nlm.nih.gov/";

fn identify<'a>(entry: &Entry, urls: &HashMap<&str, &'a Row>) -> Result<&'a Row, &'static str> {
    if !valid_key(&entry.key) {
        return Err("invalid_key");
    }
    let doi = (!entry.doi.is_empty())
        .then(|| doi_url(&entry.doi).ok_or("invalid_id"))
        .transpose()?;
    let pmid = if entry.pmid.is_empty() {
        None
    } else if kagent_core::agent::research_loop::valid_pmid(&entry.pmid) {
        Some(format!("{PMID}{}/", entry.pmid))
    } else {
        return Err("invalid_id");
    };
    if doi.is_none() && pmid.is_none() {
        return Err("invalid_id");
    }
    let ids = [(DOI, doi), (PMID, pmid)];
    let row = ids
        .iter()
        .find_map(|(_, id)| urls.get(id.as_deref()?).copied())
        .ok_or("unmatched")?;
    if row.blocked {
        return Err("blocked");
    }
    for (prefix, id) in ids {
        if let Some(url) = id {
            if urls
                .get(url.as_str())
                .is_some_and(|other| other.paper.id != row.paper.id)
                || row
                    .paper
                    .urls
                    .iter()
                    .any(|u| u.starts_with(prefix) && u != &url)
            {
                return Err("conflict_id");
            }
        }
    }
    Ok(row)
}

pub(super) fn preview(rows: &[Row], entries: &[Entry]) -> Result<Vec<Match>, String> {
    if entries.is_empty()
        || entries.len() > 2000
        || entries
            .iter()
            .any(|e| e.key.len() > 512 || e.doi.len() > 2100 || e.pmid.len() > 64)
    {
        return Err("引文键记录为空、字段过长或超过 2000 条。".into());
    }
    if secret(&json!(entries), &CredentialSnapshot::read()) {
        return Err("引文键记录含已配置的凭据。".into());
    }
    let mut urls = HashMap::new();
    let mut claimed = HashMap::new();
    for row in rows {
        for url in &row.paper.urls {
            urls.insert(url.as_str(), row);
        }
        if let Some(key) = &row.paper.zotero_key {
            claimed.insert(key.to_lowercase(), &row.paper.id);
        }
    }
    let mut key_counts = HashMap::new();
    let mut paper_counts = HashMap::new();
    let candidates: Vec<_> = entries
        .iter()
        .map(|entry| {
            *key_counts.entry(entry.key.to_lowercase()).or_insert(0) += 1;
            let hit = identify(entry, &urls);
            if let Ok(row) = hit {
                *paper_counts.entry(&row.paper.id).or_insert(0) += 1;
            }
            hit
        })
        .collect();
    Ok(entries
        .iter()
        .zip(candidates)
        .map(|(entry, hit)| {
            let lower = entry.key.to_lowercase();
            let status = match hit {
                _ if key_counts[&lower] > 1 && valid_key(&entry.key) => "duplicate_key",
                Err(status) => status,
                Ok(row) if paper_counts[&row.paper.id] > 1 => "duplicate_paper",
                Ok(row) if claimed.get(&lower).is_some_and(|id| **id != row.paper.id) => "occupied",
                Ok(row) => match &row.paper.zotero_key {
                    Some(key) if key == &entry.key => "same",
                    Some(_) => "linked",
                    None => "available",
                },
            };
            Match {
                status,
                id: hit.ok().map(|r| r.paper.id.clone()),
            }
        })
        .collect())
}

pub(super) fn apply(
    round: &mut Round,
    entries: &[Entry],
    preview: &[Match],
    indices: &[usize],
) -> Result<(), String> {
    let unique: HashSet<_> = indices.iter().copied().collect();
    if indices.is_empty() || unique.len() != indices.len() {
        return Err("请选择不重复的引文映射。".into());
    }
    for i in unique {
        let id = preview
            .get(i)
            .filter(|m| m.status == "available")
            .and_then(|m| m.id.as_ref())
            .ok_or("引文键有冲突或来源失效，请重新核对。")?;
        round.zotero.insert(id.clone(), entries[i].key.clone());
    }
    Ok(())
}

pub(super) fn export(rows: &[Row]) -> Result<String, String> {
    let mut items = Vec::new();
    for row in rows.iter().filter(|r| !r.blocked) {
        let p = &row.paper;
        let Some(key) = &p.zotero_key else { continue };
        if export::private(&p.title) {
            return Err("标题可能含有本地路径，请先核对。".into());
        }
        let mut item =
            json!({"id":export::key(&p.id),"type":"article","title":p.title,"citation-key":key});
        for url in &p.urls {
            if let Some(doi) = url.strip_prefix(DOI).filter(|v| doi_url(v).is_some()) {
                item["DOI"] = json!(doi);
            }
            if let Some(pmid) = crate::research::pubmed::id_from_url(url) {
                item["PMID"] = json!(pmid);
            }
        }
        items.push(item);
    }
    if items.is_empty() {
        return Err("本轮没有可导出的有效引文映射。".into());
    }
    let text = serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?;
    if text.len() > 8 * 1024 * 1024 || CredentialSnapshot::read().contains_key(&text) {
        return Err("引文数据超过 8 MiB 或含已配置的凭据。".into());
    }
    Ok(text)
}
