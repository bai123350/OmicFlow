use crate::agent::research_loop::{valid_pmid, DatabaseSearch, SearchKind, SearchStatus};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Database {
    PubMed,
    Crossref,
    OpenAlex,
    Arxiv,
    Doaj,
    #[serde(rename = "nasa-ntrs")]
    NasaNtrs,
}

impl Database {
    pub fn default_selection() -> Vec<Self> {
        vec![Self::Crossref]
    }

    pub fn selection(names: &str) -> Result<Vec<Self>, String> {
        let mut selected = Vec::new();
        for name in names.split([',', '，', '、']) {
            let db = [Self::PubMed, Self::Crossref, Self::OpenAlex, Self::Arxiv, Self::Doaj, Self::NasaNtrs]
                .into_iter()
                .find(|db| db.label().eq_ignore_ascii_case(name.trim()) || db.id().eq_ignore_ascii_case(name.trim()))
                .ok_or("数据库可选 PubMed、Crossref、OpenAlex、arXiv、DOAJ、NASA NTRS，多个名称用逗号分隔。")?;
            if selected.contains(&db) {
                return Err(format!("数据库 {} 重复。", db.label()));
            }
            selected.push(db);
        }
        Ok(selected)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PubMed => "PubMed",
            Self::Crossref => "Crossref",
            Self::OpenAlex => "OpenAlex",
            Self::Arxiv => "arXiv",
            Self::Doaj => "DOAJ",
            Self::NasaNtrs => "NASA NTRS",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::PubMed => "pubmed",
            Self::Crossref => "crossref",
            Self::OpenAlex => "openalex",
            Self::Arxiv => "arxiv",
            Self::Doaj => "doaj",
            Self::NasaNtrs => "nasa-ntrs",
        }
    }

    fn accepts(self, url: &str) -> bool {
        let prefix = match self {
            Self::PubMed => "https://pubmed.ncbi.nlm.nih.gov/",
            Self::Crossref => "https://doi.org/",
            Self::OpenAlex => "https://openalex.org/W",
            Self::Arxiv => "https://arxiv.org/abs/",
            Self::Doaj if url.starts_with("https://doi.org/") => "https://doi.org/",
            Self::Doaj => "https://doaj.org/article/",
            Self::NasaNtrs => "https://ntrs.nasa.gov/citations/",
        };
        url.starts_with(prefix) && verified_url(url)
    }
}

pub fn verified_url(url: &str) -> bool {
    if let Some(id) = url.strip_prefix("https://arxiv.org/abs/") {
        return valid_arxiv_id(id);
    }
    if let Some(id) = url.strip_prefix("https://doaj.org/article/") {
        return id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(id) = url.strip_prefix("https://ntrs.nasa.gov/citations/") {
        return id.len() == 11 && id.bytes().all(|b| b.is_ascii_digit());
    }
    if let Some(id) = url.strip_prefix("https://pubmed.ncbi.nlm.nih.gov/") {
        return valid_pmid(id.strip_suffix('/').unwrap_or(id));
    }
    if let Some(id) = url.strip_prefix("https://openalex.org/W") {
        return (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    }
    let Some((registrant, suffix)) = url
        .strip_prefix("https://doi.org/10.")
        .and_then(|doi| doi.split_once('/'))
    else {
        return false;
    };
    let mut numbers = registrant.split('.');
    let prefix = numbers.next().unwrap_or_default();
    (4..=9).contains(&prefix.len())
        && prefix.bytes().all(|b| b.is_ascii_digit())
        && numbers.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && !suffix.is_empty()
        && !suffix.contains(['?', '#', '\\'])
        && !suffix.chars().any(|c| c.is_control() || c.is_whitespace())
        && !suffix.split('/').any(|p| matches!(p, "." | ".."))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub title: String,
    pub details: String,
    /// The preferred source link followed by persistent identifiers from the same adapter.
    pub urls: Vec<String>,
    pub providers: Vec<Database>,
}

impl Record {
    pub fn new(title: String, details: String, urls: Vec<String>) -> Self {
        Self {
            title,
            details,
            urls,
            providers: vec![],
        }
    }

    fn has_identifier(&self, url: &str) -> bool {
        self.urls.iter().any(|prior| same_identifier(prior, url))
    }

    fn conflicts_with(&self, new: &Record) -> bool {
        // Adapter aliases from one registry must agree when both records have one.
        self.urls.iter().any(|prior| {
            new.urls.iter().any(|url| {
                prior.split('/').nth(2) == url.split('/').nth(2) && !same_identifier(prior, url)
            })
        })
    }
}

fn same_identifier(left: &str, right: &str) -> bool {
    if left.starts_with("https://pubmed.ncbi.nlm.nih.gov/") {
        left.trim_end_matches('/') == right.trim_end_matches('/')
    } else {
        left.eq_ignore_ascii_case(right)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Bibliography {
    pub databases: Vec<Database>,
    pub database_searches: Vec<DatabaseSearch>,
    pub records: Vec<Record>,
}

impl Bibliography {
    pub fn new(databases: Vec<Database>) -> Self {
        let database_searches = databases
            .iter()
            .map(|db| DatabaseSearch::planned(db.id(), db.label(), SearchKind::Topic))
            .collect();
        Self {
            databases,
            database_searches,
            records: vec![],
        }
    }

    pub fn next(&self) -> Option<Database> {
        self.databases
            .iter()
            .zip(&self.database_searches)
            .find(|(_, s)| s.status == SearchStatus::Planned)
            .map(|(db, _)| *db)
    }

    pub fn record_page(&mut self, db: Database, result: Result<Vec<Record>, String>) {
        let Some(search) = self
            .database_searches
            .iter_mut()
            .find(|s| s.database == db.id() && s.status == SearchStatus::Planned)
        else {
            return;
        };
        let rows = match result {
            Ok(rows) => rows,
            Err(reason) => {
                search.stop(SearchStatus::Failed, &reason);
                return;
            }
        };
        search.page(rows.len());
        for mut row in rows {
            if row.title.trim().is_empty() || !row.urls.first().is_some_and(|url| db.accepts(url)) {
                continue;
            }
            row.urls.retain(|url| verified_url(url));
            let mut matches = self
                .records
                .iter_mut()
                .filter(|old| row.urls.iter().any(|url| old.has_identifier(url)));
            if let Some(prior) = matches.next() {
                if matches.next().is_some() || prior.conflicts_with(&row) {
                    continue;
                }
                for url in row.urls {
                    if !prior.has_identifier(&url) {
                        prior.urls.push(url);
                    }
                }
                if !prior.providers.contains(&db) {
                    prior.providers.push(db);
                }
            } else {
                row.providers = vec![db];
                self.records.push(row);
                search.added += 1;
            }
        }
    }

    pub fn failure(&self) -> Option<String> {
        let failed: Vec<_> = self
            .database_searches
            .iter()
            .filter(|s| s.status == SearchStatus::Failed)
            .map(|s| s.label.as_str())
            .collect();
        if !failed.is_empty() {
            Some(format!("书目检索失败 · {}", failed.join("、")))
        } else if self.records.is_empty() {
            Some("所选数据库未返回可核验的书目。".into())
        } else {
            None
        }
    }

    pub fn render(&self) -> String {
        let mut text = format!("书目检索 · {} 条去重结果", self.records.len());
        for s in &self.database_searches {
            match s.status {
                SearchStatus::Succeeded => write!(
                    text,
                    "\n{} · 已读取 {} 页，返回 {} 条，新增 {} 条",
                    s.label, s.pages_read, s.returned, s.added
                ),
                SearchStatus::Failed => write!(
                    text,
                    "\n{} · 失败 · {}",
                    s.label,
                    s.reason.as_deref().unwrap_or_default()
                ),
                _ => write!(text, "\n{} · 待检索", s.label),
            }
            .unwrap();
        }
        for (i, r) in self.records.iter().enumerate() {
            let labels: Vec<_> = r.providers.iter().map(|db| db.label()).collect();
            write!(
                text,
                "\n\n{}. {}\n收录数据库 · {}",
                i + 1,
                r.title,
                labels.join("、")
            )
            .unwrap();
            if !r.details.is_empty() {
                write!(text, "\n{}", r.details).unwrap();
            }
            if let Some(url) = r.urls.first() {
                if let Some(pmid) = url.strip_prefix("https://pubmed.ncbi.nlm.nih.gov/") {
                    write!(text, "\nPMID {} · {url}", pmid.trim_end_matches('/')).unwrap();
                } else if url.starts_with("https://doi.org/") {
                    write!(text, "\nDOI：{url}").unwrap();
                } else {
                    write!(text, "\n来源链接：{url}").unwrap();
                }
            }
        }
        text
    }
}
pub fn valid_arxiv_id(value: &str) -> bool {
    if !(8..=40).contains(&value.len()) {
        return false;
    }
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (base, version) = value.rsplit_once('v').unwrap_or((value, "1"));
    if !is_digits(version) {
        return false;
    }
    if let Some((archive, serial)) = base.split_once('/') {
        return !archive.is_empty()
            && archive.as_bytes()[0].is_ascii_alphabetic()
            && archive
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || matches!(b, b'.' | b'-'))
            && serial.len() == 7
            && is_digits(serial);
    }
    base.split_once('.').is_some_and(|(date, serial)| {
        date.len() == 4 && is_digits(date) && matches!(serial.len(), 4 | 5) && is_digits(serial)
    })
}
