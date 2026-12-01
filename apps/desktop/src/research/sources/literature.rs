use super::{record, Record, Source, LIMIT};
use crate::research::{crossref, preferences::LiteratureSettings};

pub(super) const SOURCES: &[Source] = &[Source {
    id: "crossref",
    title: "Crossref",
    description: "检索各学科已登记 DOI 的出版物题录，适合核对题名、作者和出版信息。",
}];

pub(super) async fn search(source: &str, query: &str) -> Result<Vec<Record>, String> {
    match source {
        "crossref" => crossref_search(query).await,
        _ => Err("未知的文献来源。".into()),
    }
}

async fn crossref_search(query: &str) -> Result<Vec<Record>, String> {
    let settings = LiteratureSettings {
        rows: LIMIT as u8,
        ..LiteratureSettings::default()
    };
    let page = crossref::search_page(query, &settings, 0).await?;
    Ok(page
        .records
        .iter()
        .filter_map(|entry| {
            let id = entry.doi_url.strip_prefix("https://doi.org/")?;
            record(id, &entry.title, &entry.doi_url, Some(&entry.details))
        })
        .collect())
}
