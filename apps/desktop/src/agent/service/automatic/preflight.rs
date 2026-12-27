//! Check declared requirements before opening an index. Estimated cost is a
//! lower bound (one page per question per explicitly requested database).
use super::*;

pub(super) fn check(
    question: &str,
    proposal: Option<&ResearchTool>,
    proposed: &[String],
    prefs: &ExtensionPreferences,
    date: NaiveDate,
    limit: Option<u32>,
) -> Result<Option<String>, String> {
    let Some((indexes, _)) = coverage::search_list(question) else {
        return Ok(None);
    };
    if !indexes.iter().all(|s| comparison::is_paper_index(s)) {
        return Ok(None);
    }
    let topic = match proposal {
        Some(
            ResearchTool::PubmedSearch { query, .. }
            | ResearchTool::SourceSearch { query, .. }
            | ResearchTool::WispStudySearch { query },
        ) => query.as_str(),
        _ => "未指定主题",
    };
    let labels = subquestions::dimensions(question, topic, proposed);
    let facets = labels.as_ref().map_or(1, Vec::len);
    let years = PublicationYears::from_question_on(question, date)?;
    let mut reasons = Vec::new();
    if indexes.len() > 2 {
        reasons.push("每批最多同时检索 2 个论文库".to_string());
    }
    for index in &indexes {
        let name = comparison::index_label(index);
        if !prefs.enabled(index) {
            reasons.push(format!("{name} 已关闭"));
        } else if years.is_restricted()
            && *index != "pubmed"
            && !sources::find(index).is_some_and(sources::supports_publication_years)
        {
            reasons.push(format!("{name} 无法限定{}", years.label()));
        }
    }
    let minimum = facets * indexes.len();
    // Settings cap one turn, not the whole review. An ordinary two-index
    // request can continue at the saved cursor. An explicit page cap, or a
    // scope that the planner cannot represent even across turns, needs consent.
    let needs_confirmation =
        !reasons.is_empty() || coverage::requested_page_cap(question).is_some();
    if let Some(cap) = limit
        .map(|n| n as usize)
        .filter(|n| needs_confirmation && *n < minimum)
    {
        reasons.push(format!("本轮上限 {cap} 页，还缺 {} 页", minimum - cap));
    }
    if reasons.is_empty() {
        return Ok(None);
    }
    let names = indexes
        .iter()
        .map(|i| comparison::index_label(i))
        .collect::<Vec<_>>()
        .join("、");
    let detail = labels
        .map(|l| format!("（{}）", l.join("、")))
        .unwrap_or_default();
    Ok(Some(format!("检索范围需要确认，本轮尚未查询数据库。\n{names} 共 {} 库 × {facets} 题{detail}，首轮至少需 {minimum} 页。{}。\n请在新请求中指定本批要查的一至两个可用库、主题和分题，或拆成多批发送。不会自动替换来源或增加页数。",indexes.len(),reasons.join("。"))))
}
