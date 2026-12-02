use crate::research::pubmed;
use kagent_core::{
    agent::{research, research_loop::ResearchToolStatus, valid_request_id},
    chat::{Action, Conversation},
};
use serde_json::{json, Value};

pub(super) fn restore_paper_source(chat: &mut Conversation) {
    if let Some((project, material)) = saved_abstract(chat) {
        chat.restore_pubmed_paper_source(project.as_deref(), material);
    }
}

fn saved_abstract(chat: &Conversation) -> Option<(Option<String>, String)> {
    let turn = chat.history().last()?;
    if turn.action != Action::Research || turn.mode != "local" || turn.agent_run.is_some() {
        return None;
    }
    let url = turn.source_urls.first()?;
    let pmid = pubmed::id_from_url(url)?;
    let request_id = turn.request_id.as_deref()?;
    if !valid_request_id(request_id) {
        return None;
    }
    let binding = chat.review_binding(request_id)?;
    let binding: Value = serde_json::from_str(binding).ok()?;
    let project = match binding.get(1)? {
        Value::Null => None,
        Value::String(project) => Some(project.as_str()),
        _ => return None,
    };
    if chat.pubmed_paper_source(project).is_some() {
        return None;
    }
    let heading = if let Some(tool) = &turn.research_tool {
        let read = tool.pubmed_read.as_ref()?;
        let origin = &read.bibliography_request_id;
        let bibliography = chat.pubmed_bibliography(origin)?;
        if origin == request_id
            || !valid_request_id(origin)
            || tool.status != ResearchToolStatus::Succeeded
            || binding != json!(["pubmed_abstract", project, origin, read.source_id])
            || bibliography.project.as_deref() != project
            || bibliography.pmid(read.source_id) != Some(pmid)
            || read.pmid != pmid
        {
            return None;
        }
        format!("PubMed 文献摘要 · 来源 [{}]", read.source_id)
    } else {
        let command = research::paper_command(&turn.user)
            .or_else(|| research::natural_paper_command(&turn.user));
        if binding != json!(["pubmed", project])
            || command != Some(research::PaperCommand::PubMedAbstract(pmid))
        {
            return None;
        }
        "PubMed 文献摘要".into()
    };

    // Historical receipts have a title, PMID, optional publication details and DOI,
    // then a blank line separating the citation from the actual retrieved text.
    let (citation, text) = turn.answer.split_once("\n\n")?;
    let mut lines = citation.lines();
    if lines.next()? != heading
        || lines.next()?.trim().is_empty()
        || lines.next()? != format!("PMID {pmid} · {url}")
        || text.trim().is_empty()
        || text == "PubMed 未收录该文献的摘要。"
    {
        return None;
    }
    let mut extra = lines.peekable();
    if extra.peek().is_some_and(|line| {
        ["作者 ", "期刊 ", "发表日期 "]
            .iter()
            .any(|field| line.starts_with(field))
    }) {
        extra.next();
    }
    let source_doi = match turn.source_urls.as_slice() {
        [_] => None,
        [_, doi] if doi.starts_with("https://doi.org/") => Some(doi.as_str()),
        _ => return None,
    };
    let cited_doi = match extra.next() {
        Some(line) => Some(line.strip_prefix("DOI：")?),
        None => None,
    };
    if source_doi != cited_doi || extra.next().is_some() {
        return None;
    }
    let header = &turn.answer[..citation.len() + 2];
    if header.len() >= research::MAX_PAPER_MATERIAL_BYTES {
        return None;
    }
    Some((
        project.map(str::to_owned),
        pubmed::followup_abstract(header, text),
    ))
}
