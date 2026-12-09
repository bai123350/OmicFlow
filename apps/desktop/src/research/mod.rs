pub(crate) mod citation_evidence;
pub(crate) mod claim_check;
pub(crate) mod coverage;
mod crossref;
pub(crate) mod custom_mcp;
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
    query: &str,
    store: &crate::storage::chat::ChatStore,
) -> Result<String, String> {
    if crate::models::contains_provider_key(query) {
        return Err("请移除书目检索词中的凭据。".into());
    }
    let settings = preferences::LiteratureSettings::load(store).await?;
    let page = crossref::search_page(query, &settings, 0).await?;
    let text = crossref::format_search(&page, &settings);
    if page.records.is_empty() {
        return Err(text);
    }
    Ok(text)
}
