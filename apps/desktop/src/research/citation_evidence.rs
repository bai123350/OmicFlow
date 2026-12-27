use super::{byte_prefix, pubmed};
use crate::{projects::literature_summary, storage::chat::ChatStore};
use kagent_core::{
    agent::research_loop::{CitationEvidence, EvidenceLevel, SourceEvidence, WispStudyLocation},
    chat::{ChatTurn, Conversation},
};
use reqwest::Url;
use serde_json::Value;

pub(crate) mod clauses;

const MAX_SOURCE_TITLE: usize = 500;
const MAX_SOURCE_TEXT: usize = 1400;
const MAX_RECEIPT_BYTES: usize = 32 * 1024;

pub(crate) fn level(raw: &str) -> EvidenceLevel {
    match raw {
        "摘要" => EvidenceLevel::Abstract,
        "全文节选" => EvidenceLevel::FulltextExcerpt,
        _ => EvidenceLevel::Bibliography,
    }
}

pub(crate) fn observed(
    id: usize,
    title: &str,
    level: EvidenceLevel,
    raw: Option<&str>,
) -> SourceEvidence {
    let text = raw.filter(|text| {
        level != EvidenceLevel::Bibliography
            && !text.trim().is_empty()
            && !crate::models::contains_provider_key(text)
    });
    let excerpt = text.map(|value| match level {
        EvidenceLevel::Abstract => pubmed::abstract_within_bytes(value, MAX_SOURCE_TEXT),
        _ => byte_prefix(value, MAX_SOURCE_TEXT).into(),
    });
    SourceEvidence {
        id,
        title: byte_prefix(title, MAX_SOURCE_TITLE).to_owned(),
        level,
        truncated: excerpt.as_deref().zip(text).is_some_and(|(short, raw)| {
            short.len() < raw.len() || short.contains(pubmed::ABSTRACT_GAP)
        }),
        text: excerpt.map(std::borrow::Cow::into_owned),
        page: None,
        wisp_study: None,
    }
}

pub(crate) fn pubmed_source(id: usize, article: &pubmed::Evidence) -> SourceEvidence {
    let kind = if article.text.is_some() {
        EvidenceLevel::Abstract
    } else {
        EvidenceLevel::Bibliography
    };
    observed(id, &article.title, kind, article.text.as_deref())
}

pub(crate) fn receipt(
    project: Option<&str>,
    sources: impl IntoIterator<Item = SourceEvidence>,
) -> Option<CitationEvidence> {
    let mut bytes = MAX_RECEIPT_BYTES;
    let mut saved = Vec::new();
    for mut item in sources {
        let len = |source: &SourceEvidence| {
            serde_json::to_vec(source).map_or(usize::MAX, |s| s.len().saturating_add(1))
        };
        let mut cost = len(&item);
        if cost > bytes && item.text.take().is_some() {
            item.truncated = true;
            cost = len(&item);
        }
        let Some(left) = bytes.checked_sub(cost) else {
            break;
        };
        saved.push(item);
        bytes = left;
    }
    (!saved.is_empty()).then(|| CitationEvidence {
        project: project.map(str::to_owned),
        sources: saved,
        facet_summary: None,
        facets: Vec::new(),
        facet_trace: None,
        claims: Vec::new(),
    })
}

/// Keep extraction and archived coverage checks on the same sentence boundaries.
/// Include uncited sentences here so an omitted reference cannot appear verified.
pub(crate) fn claim_sentences(answer: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut fence = None;
    for line in answer.lines() {
        let trimmed = line.trim_start_matches(' ');
        let marker = trimmed.as_bytes().first().copied();
        let length = trimmed.bytes().take_while(|ch| Some(*ch) == marker).count();
        if matches!(marker, Some(b'`' | b'~')) && length >= 3 {
            if let Some((opening, count)) = fence {
                if marker == opening && length >= count && trimmed[length..].trim().is_empty() {
                    fence = None;
                }
            } else {
                fence = Some((marker, length));
            }
        } else if fence.is_none() && !line.starts_with("    ") && !line.starts_with('\t') {
            let line = prose_line(trimmed);
            let mut start = 0;
            for (index, ch) in line.char_indices() {
                if index < start {
                    continue;
                }
                let mut end = index + ch.len_utf8();
                let suffix = &line[end..];
                // A trailing citation belongs to the preceding sentence. Periods
                // inside numbers and identifiers do not end a sentence.
                if suffix.is_empty()
                    || matches!(ch, '。' | '！' | '？')
                    || (matches!(ch, '.' | '!' | '?')
                        && (suffix.starts_with(char::is_whitespace) || suffix.starts_with('[')))
                {
                    while let Some((digits, rest)) = line[end..]
                        .trim_start()
                        .strip_prefix('[')
                        .and_then(|tail| tail.split_once(']'))
                    {
                        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                            break;
                        }
                        end = line.len() - rest.len();
                    }
                    let sentence = line[start..end].trim();
                    if !sentence.is_empty() {
                        result.push(sentence);
                    }
                    start = end;
                }
            }
        }
    }
    result
}

fn prose_line(line: &str) -> &str {
    if let Some((marker, text)) = line.split_once(' ') {
        if matches!(marker, "-" | "+" | "*" | ">")
            || marker
                .strip_suffix(['.', ')'])
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        {
            return text.trim_start();
        }
    }
    line
}

fn valid_paper(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn legacy_wisp_page(address: &str) -> Option<u32> {
    let (paper, page) = address.strip_prefix("WispStudy · ")?.split_once(" · 第 ")?;
    let page: u32 = page.strip_suffix(" 页")?.parse().ok()?;
    (valid_paper(paper) && page > 0).then_some(page)
}

pub(crate) fn scope_history(chat: &Conversation, turn: &mut ChatTurn, project: Option<&str>) {
    let Some(tool) = &mut turn.research_tool else {
        return;
    };
    if let Some(recorded) = &tool.source_evidence {
        if recorded.project.as_deref() != project {
            tool.source_evidence = None;
        }
        return;
    }
    let saved = turn
        .request_id
        .as_deref()
        .and_then(|id| chat.literature_excerpts(project, id));
    let Some(excerpts) = saved.and_then(Value::as_array) else {
        return;
    };
    let Some(rows) = literature_summary::sources_for_turn(chat, turn, project) else {
        return;
    };
    let items = rows.iter().filter_map(|row| {
        let mut entries = excerpts
            .iter()
            .filter(|saved| saved["id"].as_u64() == Some(row.id as u64));
        let entry = entries.next()?;
        if entries.next().is_some() {
            return None;
        }
        let address = entry["address"].as_str()?;
        let kind = level(entry["level"].as_str()?);
        let page = if kind == EvidenceLevel::FulltextExcerpt
            && row.details.lines().next() == Some(address)
        {
            legacy_wisp_page(address)
        } else {
            None
        };
        if !row.urls.iter().any(|url| url == address) && page.is_none() {
            return None;
        }
        let mut item = observed(row.id, &row.title, kind, entry["text"].as_str());
        item.truncated |= entry["truncated"] == true;
        item.page = page;
        Some(item)
    });
    if let Some(tool) = &mut turn.research_tool {
        tool.source_evidence = receipt(project, items);
    }
}

fn wisp_page_url(location: &WispStudyLocation) -> Option<Url> {
    let library = location.library_id.strip_prefix("L-")?;
    if !(1..=80).contains(&library.len())
        || !library
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || !valid_paper(&location.paper_id)
        || location.page == 0
    {
        return None;
    }
    let mut url = Url::parse("wisp-study://open").ok()?;
    url.query_pairs_mut()
        .append_pair("library", &location.library_id)
        .append_pair("paper", &location.paper_id)
        .append_pair("page", &location.page.to_string());
    Some(url)
}

fn pinned_page(chat: &Conversation, project: &str, request: &str, source: usize) -> Option<Url> {
    let mut turns = chat
        .history()
        .iter()
        .filter(|turn| turn.request_id.as_deref() == Some(request));
    let turn = turns.next().or_else(|| {
        chat.latest_task()
            .filter(|turn| turn.request_id.as_deref() == Some(request))
    })?;
    if turns.next().is_some() || !literature_summary::belongs_to_project(chat, turn, Some(project))
    {
        return None;
    }
    let tool = turn.research_tool.as_ref()?;
    if !tool
        .source_providers
        .iter()
        .any(|row| row.id == source && row.providers.iter().any(|p| p == "wisp-study"))
    {
        return None;
    }
    let saved = tool
        .source_evidence
        .as_ref()
        .filter(|data| data.project.as_deref() == Some(project))?;
    let mut rows = saved.sources.iter().filter(|row| row.id == source);
    let row = rows.next()?;
    let page = row.wisp_study.as_ref()?;
    if rows.next().is_some() || row.page != Some(page.page) {
        return None;
    }
    wisp_page_url(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::agent::research_loop::{
        ResearchToolActivity, ResearchToolStatus, SourceProviders,
    };
    use serde_json::json;

    const PROJECT: &str = "project-a";
    const REQUEST: &str = "00000000-0000-4000-8000-000000000041";
    const PAGE: &str = "WispStudy · paper_1 · 第 4 页";

    fn source_record(chat: &mut Conversation, location: Option<WispStudyLocation>) -> ChatTurn {
        let source_evidence = location.map(|location| {
            let mut source = observed(
                1,
                "Paper",
                EvidenceLevel::FulltextExcerpt,
                Some("Captured passage"),
            );
            source.page = Some(location.page);
            source.wisp_study = Some(location);
            receipt(Some(PROJECT), [source]).unwrap()
        });
        chat.record_pubmed_result(
            Some((REQUEST, json!(["automatic-research", PROJECT, null, 1]).to_string())),
            "Read the paper",
            format!("科研回答\n\n模型总结 [1]。\n\n来源\n\n[1] Paper · 全文节选\n{PAGE}\n原文节选 · Model-answer text"),
            Vec::new(),
            Some(ResearchToolActivity {
                label: "WispStudy MCP".into(),
                status: ResearchToolStatus::Succeeded,
                database_searches: Vec::new(),
                source_providers: vec![SourceProviders::single(1, "wisp-study")],
                pubmed_bibliography: None,
                pubmed_read: None,
                dataset_search: None,
                can_continue: false,
                continuation_project: None,
                source_relations: Vec::new(),
                synthesis_sources: None,
                source_evidence,
            }),
        )
    }

    #[test]
    fn opens_only_the_persisted_wisp_study_source_for_the_requested_project_and_number() {
        let mut chat = Conversation::default();
        let location = WispStudyLocation {
            library_id: "L-test".into(),
            paper_id: "paper_1".into(),
            page: 4,
        };
        source_record(&mut chat, Some(location));
        let stored = serde_json::to_string(&chat).unwrap();
        let chat: Conversation = serde_json::from_str(&stored).unwrap();
        let url = pinned_page(&chat, PROJECT, REQUEST, 1).unwrap();
        assert_eq!(
            url.as_str(),
            "wisp-study://open?library=L-test&paper=paper_1&page=4"
        );
        assert!(pinned_page(&chat, "project-b", REQUEST, 1).is_none());
        assert!(pinned_page(&chat, PROJECT, REQUEST, 2).is_none());
        assert!(pinned_page(&chat, PROJECT, "another-request", 1).is_none());
        let mut out_of_scope = chat.history()[0].clone();
        scope_history(&chat, &mut out_of_scope, None);
        assert!(out_of_scope
            .research_tool
            .unwrap()
            .source_evidence
            .is_none());
    }

    #[test]
    fn legacy_excerpt_uses_saved_material_and_page_but_cannot_open_an_unpinned_library() {
        let mut chat = Conversation::default();
        let mut turn = source_record(&mut chat, None);
        scope_history(&chat, &mut turn, Some(PROJECT));
        assert!(turn
            .research_tool
            .as_ref()
            .unwrap()
            .source_evidence
            .is_none());
        chat.remember_literature_excerpts(
            Some(PROJECT),
            REQUEST,
            json!([
                {"id":1,"address":PAGE,"level":"全文节选","text":"Saved host excerpt"}
            ]),
        );
        scope_history(&chat, &mut turn, Some("project-b"));
        assert!(turn
            .research_tool
            .as_ref()
            .unwrap()
            .source_evidence
            .is_none());
        scope_history(&chat, &mut turn, Some(PROJECT));
        let sources = turn.research_tool.unwrap().source_evidence.unwrap().sources;
        assert_eq!(sources[0].text.as_deref(), Some("Saved host excerpt"));
        assert_eq!(sources[0].page, Some(4));
        assert!(pinned_page(&chat, PROJECT, REQUEST, 1).is_none());
    }
}

#[tauri::command]
pub(crate) async fn open_wisp_study_source(
    project_path: String,
    session_id: i64,
    request_id: String,
    source_id: usize,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    if project_path.is_empty()
        || session_id <= 0
        || source_id == 0
        || !kagent_core::agent::valid_request_id(&request_id)
    {
        return Err("文献来源编号无效。".into());
    }
    let _session = store.session_gate.read().await;
    let chat = store.transcript_for_export(session_id).await?;
    let url = pinned_page(&chat, &project_path, &request_id, source_id)
        .ok_or("当前项目和会话中没有可打开的 WispStudy 文献页。")?;
    #[cfg(windows)]
    return super::doi::shell_open(&url)
        .map_err(|_| "无法打开 WispStudy。请确认已通过安装包安装，或复制页码后手动查看。".into());
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let opened = crate::model_credentials::command_without_model_keys(opener)
            .arg(url.as_str())
            .status()
            .await
            .is_ok_and(|status| status.success());
        if opened {
            Ok(())
        } else {
            Err("无法打开 WispStudy。可复制页码后手动查看。".into())
        }
    }
}
