use super::DesktopAgent;
use crate::{
    research::{extensions::ExtensionPreferences, numbers::source_number, pubmed},
    servers::local_console::Source,
};
use kagent_core::{
    agent::research_loop::{PubmedRead, ResearchToolActivity, ResearchToolStatus},
    chat::{ChatTurn, ResearchFocus},
};
use serde_json::json;

// Match a whole ordinal request. Numbers embedded in a new topic or a PMID
// command refer to different things and should follow the normal router.
fn ordinal(question: &str) -> Option<&str> {
    let question = question
        .trim()
        .trim_end_matches(['。', '.', '！', '!', '？', '?'])
        .trim();
    let question = question.strip_prefix("请").unwrap_or(question).trim();
    let question = question.strip_prefix("帮我").unwrap_or(question).trim();
    let rest = [
        "读一下",
        "看一下",
        "看看",
        "阅读",
        "读取",
        "查看",
        "打开",
        "读",
        "看",
    ]
    .iter()
    .find_map(|verb| question.strip_prefix(verb))
    .unwrap_or(question)
    .trim();
    let item = rest.strip_suffix("摘要")?.trim_end();
    let item = item.strip_suffix("的").unwrap_or(item).trim_end();
    let item = item.strip_prefix("来源").unwrap_or(item).trim();
    if let Some(index) = item.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(index.trim());
    }
    let item = item.strip_prefix('第')?.trim();
    ["篇文献", "篇论文", "篇文章", "条文献", "条题录", "篇", "条"]
        .iter()
        .find_map(|unit| item.strip_suffix(unit))
        .map(str::trim)
}

pub(super) fn read_binding(project: Option<&str>, origin: &str, number: usize) -> String {
    json!(["pubmed_abstract", project, origin, number]).to_string()
}

pub(super) async fn try_read(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    expected_origin: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let Some(token) = ordinal(question) else {
        return Ok(None);
    };
    let number =
        source_number(token).ok_or("请提供一个有效的文献编号，例如「读第 4 篇的摘要」。")?;
    let id = request_id
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let id = id.as_str();
    let _running = agent.store.start_review(id)?;
    let (revision, mut chat) = match expected_origin {
        Some(origin) => {
            agent
                .store
                .load_for_bibliography(agent.session_id, origin)
                .await?
        }
        None => agent.store.load().await?,
    };
    let project = agent.console.project;
    let prior = chat
        .history()
        .iter()
        .chain(chat.latest_task())
        .find(|t| t.request_id.as_deref() == Some(id));
    let prior_origin = prior
        .and_then(|t| t.research_tool.as_ref()?.pubmed_read.as_ref())
        .map(|read| read.bibliography_request_id.as_str());
    let origin = expected_origin
        .or(prior_origin)
        .or_else(|| chat.research_focus().map(|focus| focus.origin.as_str()))
        .or_else(|| chat.current_pubmed_bibliography_id())
        .ok_or("当前对话没有可按编号阅读的文献书目，请先检索文献。")?
        .to_owned();
    if origin == id {
        return Err("读取摘要需要新的请求编号。".into());
    }
    let binding = read_binding(project, &origin, number);
    if let Some(turn) = chat.cached_review(id, &binding, question)? {
        return Ok(Some(turn));
    }
    if !ExtensionPreferences::load(agent.store)
        .await?
        .enabled("pubmed")
    {
        return Err("PubMed MCP 已关闭，可在设置的 MCP 页面启用。".into());
    }
    // A link replay retains the original receipt ID, including when the
    // bibliography itself has left the bounded conversation snapshot.
    if expected_origin.is_none()
        && chat.pubmed_bibliography(&origin).is_none()
        && !chat
            .history()
            .iter()
            .any(|t| t.request_id.as_ref() == Some(&origin))
    {
        let (current, restored) = agent
            .store
            .load_for_bibliography(agent.session_id, &origin)
            .await?;
        if current != revision {
            return Err("对话已更新，请重新选择文献。".into());
        }
        chat = restored;
    }
    let bibliography = chat
        .pubmed_bibliography(&origin)
        .filter(|bib| bib.project.as_deref() == project)
        .ok_or("当前项目和会话没有这项文献书目，请重新检索或切回原项目。")?;
    let pmid = bibliography
        .pmid(number)
        .ok_or("该书目编号没有可核验的 PMID，请选择带有「读摘要」的文献。")?;
    let checkpoint = agent.numbered_checkpoint(&chat, id, &origin).await?;
    let can_continue = checkpoint.is_some();
    let read = PubmedRead {
        bibliography_request_id: origin.clone(),
        source_id: number,
        pmid: pmid.to_owned(),
    };
    let label = "PubMed MCP · 读取摘要";
    let operation = agent.console.start(Source::Research, label)?;
    operation.append(&format!("文献 [{number}] · PMID {pmid}"));
    let article = match pubmed::abstract_by_pmid(pmid).await {
        Ok(article) => article,
        Err(error) => {
            operation.finish(Err(&error));
            return Err(error);
        }
    };
    let answer = article.display_abstract(Some(number));
    if let Some(checkpoint) = checkpoint {
        let updated = match super::automatic::include_numbered_abstract(
            checkpoint, project, number, &article,
        ) {
            Ok(updated) => updated,
            Err(error) => {
                operation.finish(Err(&error));
                return Err(error);
            }
        };
        chat.remember_literature_cursor(project, &read.bibliography_request_id, updated);
    }
    let status = if article.text.is_some() {
        operation.finish(Ok(&answer));
        ResearchToolStatus::Succeeded
    } else {
        operation.no_results(&answer);
        ResearchToolStatus::NoResults
    };
    let turn = chat.record_pubmed_result(
        Some((id, binding)),
        question,
        answer,
        article.source_urls().collect(),
        Some(ResearchToolActivity {
            database_searches: Vec::new(),
            source_providers: vec![kagent_core::agent::research_loop::SourceProviders::single(
                number, "pubmed",
            )],
            label: label.into(),
            status,
            pubmed_read: Some(read),
            dataset_search: None,
            pubmed_bibliography: None,
            can_continue,
            continuation_project: project.filter(|_| can_continue).map(str::to_owned),
            source_relations: Vec::new(),
            synthesis_sources: None,
            source_evidence: crate::research::citation_evidence::receipt(
                project,
                [crate::research::citation_evidence::pubmed_source(
                    number, &article,
                )],
            ),
        }),
    );
    chat.set_research_focus(ResearchFocus {
        origin,
        selection: Some(vec![number]),
        awaiting_clarification: false,
    });
    if let Some(material) = article.followup_material(Some(number)) {
        chat.remember_pubmed_paper_source(project, material);
    }
    // Keep the ordinary bounded follow-up and model context untouched. The
    // extra reading copy is authorized in the same transaction as the receipt.
    let batch = project
        .zip(article.text)
        .map(|(project, text)| crate::storage::passages::Batch {
            project: project.into(),
            session: agent.session_id,
            origin: id.to_owned(),
            items: vec![crate::storage::passages::Material {
                number,
                title: article.title,
                address: article.url,
                level: "摘要".into(),
                text,
            }],
        });
    agent
        .store
        .save_with_passages(revision, chat, batch)
        .await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_only_one_whole_bibliography_reference() {
        for (command, n) in [
            ("读第 4 篇的摘要", 4),
            ("请帮我阅读第十二篇文献的摘要。", 12),
            ("查看 [３] 的摘要", 3),
            ("读一下来源 [４] 的摘要", 4),
            ("看看第十五篇摘要", 15),
        ] {
            assert_eq!(ordinal(command).and_then(source_number), Some(n));
        }
        for command in [
            "PubMed摘要：12",
            "找第 3 期的论文",
            "读第 2 篇的摘要，再检索乳腺癌",
            "读第 0 篇摘要",
            "读第1和3篇摘要",
        ] {
            assert_eq!(ordinal(command).and_then(source_number), None);
        }
    }
}
