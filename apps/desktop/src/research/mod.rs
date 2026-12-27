pub(crate) mod citation_evidence;
pub(crate) mod claim_check;
pub(crate) mod cooldown;
pub(crate) mod coverage;
mod crossref;
pub(crate) mod custom_mcp;
pub(crate) mod discovery;
#[cfg(test)]
tokio::task_local! {
    pub(crate) static CROSSREF_ENDPOINT: String;
}
pub(crate) mod doi;
pub(crate) mod extensions;
pub(crate) mod local;
mod mcp_stdio;
pub(crate) mod numbers;
pub(crate) mod paper_skills;
pub(crate) mod pdf_ocr;
pub(crate) mod preferences;
pub(crate) mod publication_years;
pub(crate) mod pubmed;
pub(crate) mod review;
pub(crate) mod sources;
pub(crate) mod wisp_study;

pub(crate) fn byte_prefix(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A mixed research plan requires a verifiable bibliography for its join step.
pub(crate) async fn plan_bibliography(
    work: &crate::storage::mixed::MixedWork,
    store: &crate::storage::chat::ChatStore,
    database: kagent_core::agent::mixed::Database,
) -> Result<Vec<kagent_core::agent::mixed::bibliography::Record>, String> {
    use kagent_core::agent::mixed::{bibliography::Record, Database};
    let query = work.topic.as_str();
    if !sources::public_query(query) {
        return Err("请为计划填写可公开发送的书目检索词。".into());
    }
    if !extensions::ExtensionPreferences::load(store)
        .await?
        .enabled(database.id())
    {
        return Err(format!("{} 已在 MCP 设置中关闭。", database.label()));
    }
    // Fix relative publication periods to the calendar date the plan was registered.
    let mut years = publication_years::PublicationYears::from_question_on(
        &format!("{}\n{query}", work.goal),
        work.requested_on,
    )?;
    match database {
        Database::Crossref => {
            let settings = preferences::LiteratureSettings::load(store).await?;
            years.intersect(settings.from_year, settings.to_year);
            let page =
                crossref::search(query, &settings, 0, crossref::Scope::Bibliography, years).await?;
            Ok(page
                .records
                .into_iter()
                .map(|r| Record::new(r.title, r.details, vec![r.doi_url]))
                .collect())
        }
        Database::PubMed => {
            let query = pubmed::Query::new(query)?;
            let page = pubmed::SearchPages::new(query)
                .with_publication_years(years)
                .next(pubmed::PAGE_SIZE)
                .await?;
            Ok(page
                .articles
                .into_iter()
                .map(|a| {
                    let urls = a.source_urls().collect();
                    Record::new(a.title, a.bibliography.display(), urls)
                })
                .collect())
        }
        Database::OpenAlex | Database::Arxiv | Database::Doaj | Database::NasaNtrs => {
            let source = sources::find(database.id())
                .ok_or_else(|| format!("缺少 {} 书目来源。", database.label()))?;
            let page = sources::search_mounted_page_in_years(source, query, 0, years).await?;
            Ok(page
                .records
                .into_iter()
                .map(|r| {
                    let urls = std::iter::once(r.url).chain(r.identity_urls).collect();
                    Record::new(r.title, r.detail.unwrap_or_default(), urls)
                })
                .collect())
        }
    }
}
