mod evidence;

use super::ProjectStore;
use crate::storage::chat::ChatStore;
use kagent_core::{
    agent::research_loop::{RelationDirection, StopReason},
    chat::{Action, ChatTurn},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt::Write as _, io::Write, path::Path};
use tauri::State;

const SECTION: &str = "report";

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    #[default]
    Markdown,
    Text,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ReportSettings {
    format: Format,
    include_questions: bool,
    include_evidence: bool,
}

impl Default for ReportSettings {
    fn default() -> Self {
        Self {
            format: Format::Markdown,
            include_questions: true,
            include_evidence: true,
        }
    }
}

#[tauri::command]
pub(crate) async fn get_report_settings(
    store: State<'_, ChatStore>,
) -> Result<ReportSettings, String> {
    store.read_research_setting(SECTION).await
}

#[tauri::command]
pub(crate) async fn save_report_settings(
    settings: ReportSettings,
    store: State<'_, ChatStore>,
) -> Result<ReportSettings, String> {
    store.write_research_setting(SECTION, settings).await?;
    Ok(settings)
}

#[derive(Serialize)]
pub(crate) struct ExportedReport {
    path: String,
    turns: usize,
}

// Preserve transcript text while preventing chat messages from introducing Markdown
// images, HTML, or headings in an exported research record.
pub(crate) fn literal(source: &str, format: Format) -> String {
    if format == Format::Text {
        return source.to_owned();
    }
    let mut text = String::with_capacity(source.len());
    for ch in source.chars() {
        match ch {
            '<' => text.push_str("&lt;"),
            '>' => text.push_str("&gt;"),
            '&' => text.push_str("&amp;"),
            '\n' => text.push_str("  \n"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '#' | '!' | '|' | '~' => {
                text.push('\\');
                text.push(ch);
            }
            _ => text.push(ch),
        }
    }
    text
}

fn render(session: i64, turns: &[ChatTurn], settings: ReportSettings) -> String {
    let markdown = settings.format == Format::Markdown;
    let heading = if markdown { "# " } else { "" };
    let section = if markdown { "## " } else { "" };
    let mut body = format!(
        "{heading}科研会话 {session}\n\n已保存的对话 · {} 轮\n",
        turns.len()
    );
    for (index, turn) in turns.iter().enumerate() {
        let label = if turn.mode == "replay" {
            "历史调研回执"
        } else if turn.action == Action::LiteratureSearch && turn.agent_run.is_some() {
            "书目迭代调研"
        } else if turn.mode == "local" && turn.action == Action::LiteratureSearch {
            "Crossref 书目检索"
        } else if turn.mode == "local" {
            "本地回复"
        } else {
            "模型回复"
        };
        writeln!(body, "\n{section}第 {} 轮 · {label}\n", index + 1).unwrap();
        if let Some(run) = &turn.agent_run {
            let reason = match run.stop_reason {
                StopReason::Completed => "已完成",
                StopReason::Checkpoint => "已保存检索进度",
                StopReason::UserStopped => "用户已停止",
                StopReason::IterationLimit => "达到迭代上限",
                StopReason::SearchPageLimit => "达到书目检索页数上限",
                StopReason::EvidenceExhausted => "本轮取证已结束",
                StopReason::InsufficientEvidence => "可用于综述的证据不足",
                StopReason::ToolError => "工具调用失败",
                StopReason::ModelError => "模型决策失败",
                StopReason::LocalOnly => "本地模式",
            };
            write!(
                body,
                "Agent 决策 {}/{} 轮 · 工具调用 {} 次 · {reason}",
                run.iterations, run.max_iterations, run.tool_calls
            )
            .unwrap();
            if let Some(pages) = run.max_search_pages {
                write!(body, " · 最多检索 {pages} 页").unwrap();
            }
            if let Some(sources) = run.max_context_sources {
                write!(body, " · 每轮模型最多可见 {sources} 条书目").unwrap();
            }
            body.push_str("\n\n");
        }
        if settings.include_questions {
            writeln!(body, "提问\n\n{}\n", literal(&turn.user, settings.format)).unwrap();
        }
        // Keep the original turn verbatim, including its evidence limits, even
        // when exporting without the detailed source list. Never copy excerpts
        // or project identifiers into another project's transcript.
        if let Some(tool) = &turn.research_tool {
            let origin = tool
                .source_evidence
                .as_ref()
                .and_then(|e| e.project.as_deref());
            if let Some(check) = super::literature_summary::assess(turn, origin) {
                body.push_str(if check.limited() {
                    "待核实的综述草稿，存在证据局限，不能作为已确认的研究结果。\n\n"
                } else {
                    "已定位引文，尚未证实解释。\n\n"
                });
            }
        }
        // An iterative review can contain model-written text next to Crossref's source list.
        let verified_sources = (markdown
            && matches!(turn.action, Action::LiteratureSearch | Action::Research))
        .then(|| {
            turn.source_urls
                .iter()
                .map(String::as_str)
                .collect::<HashSet<_>>()
        });
        let legacy_local_list = turn.action == Action::LiteratureSearch
            && turn.mode == "local"
            && turn.agent_run.is_none()
            && turn.source_urls.is_empty();
        for line in turn.answer.lines() {
            if let Some(sources) = &verified_sources {
                if let Some((pmid, url)) = line
                    .strip_prefix("PMID ")
                    .and_then(|text| text.split_once(" · "))
                    .filter(|(id, url)| {
                        sources.contains(url)
                            && crate::research::pubmed::id_from_url(url) == Some(*id)
                    })
                {
                    writeln!(body, "PMID {pmid} · <{url}>  ").unwrap();
                    continue;
                }
                if let Some(url) = line
                    .strip_prefix("来源链接：")
                    .filter(|url| sources.contains(*url))
                    .and_then(crate::research::sources::citation_url)
                {
                    writeln!(body, "来源链接：<{url}>  ").unwrap();
                    continue;
                }
                if let Some(url) = line.strip_prefix("DOI：").filter(|url| {
                    (legacy_local_list || sources.contains(*url))
                        && url.strip_prefix("https://doi.org/").is_some_and(|suffix| {
                            !suffix.is_empty()
                                && !suffix
                                    .chars()
                                    .any(|c| c.is_whitespace() || matches!(c, '<' | '>'))
                        })
                }) {
                    writeln!(body, "DOI：<{url}>  ").unwrap();
                    continue;
                }
            }
            writeln!(
                body,
                "{}{}",
                literal(line, settings.format),
                if markdown { "  " } else { "" }
            )
            .unwrap();
        }
        if let Some(tool) = turn
            .research_tool
            .as_ref()
            .filter(|_| settings.include_evidence)
        {
            evidence::write_synthesis_materials(&mut body, turn, tool);
            let mut printed = HashSet::new();
            for edge in &tool.source_relations {
                let (citing, cited) = match edge.direction {
                    RelationDirection::References => (edge.seed, edge.related),
                    RelationDirection::CitedBy => (edge.related, edge.seed),
                };
                if !printed.insert((citing, cited)) {
                    continue;
                }
                if printed.len() == 1 {
                    body.push_str("\nOpenAlex 收录的文献引用关系\n\n");
                }
                writeln!(body, "- 来源 [{citing}] 引用了来源 [{cited}]").unwrap();
            }
        }
        if settings.include_evidence && !turn.evidence.is_empty() {
            body.push_str("\n采样依据\n\n");
            for item in &turn.evidence {
                let clock = item
                    .last_success_ms
                    .map(|ms| format!("Unix 毫秒 {ms}"))
                    .unwrap_or_else(|| "暂无成功样本".into());
                let stale = if item.stale { " · 样本陈旧" } else { "" };
                writeln!(
                    body,
                    "- {} · {} · {clock}{stale}",
                    literal(&item.host, settings.format),
                    literal(&item.status, settings.format)
                )
                .unwrap();
            }
        }
    }
    body
}

impl ProjectStore {
    fn write_report(
        &self,
        project: &str,
        session: i64,
        turns: &[ChatTurn],
        settings: ReportSettings,
    ) -> Result<ExportedReport, String> {
        if turns.is_empty() {
            return Err("此会话还没有可导出的已保存回复。".into());
        }
        if !self.list()?.iter().any(|p| p.path == project) {
            return Err("请从项目首页打开导出目标文件夹。".into());
        }
        let directory = Path::new(project);
        #[cfg(windows)]
        let _held = crate::research::local::hold_local_directories(directory)?;
        #[cfg(not(windows))]
        super::check_local_directory(directory)?;
        let error = |e| format!("导出科研记录失败：{e}");
        let ext = match settings.format {
            Format::Markdown => "md",
            Format::Text => "txt",
        };
        let mut file = tempfile::Builder::new()
            .prefix(".kagent-")
            .tempfile_in(directory)
            .map_err(error)?;
        file.write_all(render(session, turns, settings).as_bytes())
            .map_err(error)?;
        file.as_file().sync_all().map_err(error)?;
        let suffix = file
            .path()
            .file_name()
            .expect("temporary report filename")
            .to_string_lossy();
        let path = directory.join(format!(
            "科研记录-会话{session}-{}.{ext}",
            suffix.trim_start_matches(".kagent-")
        ));
        file.persist_noclobber(&path).map_err(|e| error(e.error))?;
        Ok(ExportedReport {
            path: path.to_string_lossy().into_owned(),
            turns: turns.len(),
        })
    }
}

#[tauri::command]
pub(crate) async fn export_session_report(
    project_path: String,
    session_id: i64,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<ExportedReport, String> {
    let transcript = store.transcript_for_export(session_id).await?;
    let settings = store.read_research_setting(SECTION).await?;
    projects
        .run(move |p| p.write_report(&project_path, session_id, transcript.history(), settings))
        .await
}

#[cfg(test)]
mod status_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::agent::research_loop::AgentRun;
    use kagent_core::chat::Evidence;

    #[test]
    fn transcript_warns_before_unreviewed_claims_even_if_details_are_off() {
        let url = "https://pubmed.ncbi.nlm.nih.gov/101/";
        let turn: ChatTurn = serde_json::from_value(serde_json::json!({
            "action":"research", "mode":"model", "user":"查文献", "evidence":[],
            "answer":format!("科研回答\n\n该结果有待核实 [1]。\n\n来源\n\n[1] Paper · 摘要\nPMID 101 · {url}"),
            "source_urls":[url],
            "research_tool":{"label":"PubMed","status":"succeeded",
                "synthesis_sources":[{"id":1,"level":"摘要","text_truncated":false}],
                "source_evidence":{"project":"private project","sources":[
                    {"id":1,"title":"Paper","level":"abstract","text":"private excerpt"}
                ]}}
        })).unwrap();
        for format in [Format::Text, Format::Markdown] {
            let report = render(
                1,
                std::slice::from_ref(&turn),
                ReportSettings {
                    format,
                    include_evidence: false,
                    ..ReportSettings::default()
                },
            );
            assert!(
                report.find("待核实的综述草稿").unwrap() < report.find("该结果有待核实").unwrap()
            );
            assert!(!report.contains("private"));
        }
    }

    #[test]
    fn report_exports_verified_citation_directions_when_evidence_is_included() {
        let turn: ChatTurn = serde_json::from_value(serde_json::json!({
            "action":"research", "mode":"model", "user":"梳理研究", "evidence":[],
            "answer":"来源\n\n[1] Seed\n元数据\n\n[2] Earlier\n元数据\n\n[3] Later\n元数据",
            "research_tool":{"label":"PubMed MCP", "status":"succeeded", "source_relations":[
                {"seed":1,"related":2,"direction":"references"},
                {"seed":1,"related":3,"direction":"cited_by"},
                {"seed":2,"related":1,"direction":"cited_by"}
            ]}
        }))
        .unwrap();
        for format in [Format::Markdown, Format::Text] {
            let settings = ReportSettings {
                format,
                ..ReportSettings::default()
            };
            let turns = std::slice::from_ref(&turn);
            let report = render(1, turns, settings);
            assert_eq!(report.matches("来源 [1] 引用了来源 [2]").count(), 1);
            assert_eq!(report.matches("来源 [3] 引用了来源 [1]").count(), 1);
            assert!(!render(
                1,
                turns,
                ReportSettings {
                    include_evidence: false,
                    ..settings
                }
            )
            .contains("文献引用关系"));
        }
    }

    #[test]
    fn exported_review_keeps_its_budget_and_marks_only_observed_dois_as_sources() {
        let turn = ChatTurn {
            user: "调研文献：示例".into(),
            action: Action::LiteratureSearch,
            mode: "model".into(),
            answer: "DOI：https://doi.org/10.1234/invented\nDOI：https://doi.org/10.1234/seen"
                .into(),
            source_urls: vec!["https://doi.org/10.1234/seen".into()],
            agent_run: Some(AgentRun {
                iterations: 2,
                max_iterations: 10,
                max_search_pages: Some(1),
                max_context_sources: Some(3),
                tool_calls: 1,
                stop_reason: StopReason::SearchPageLimit,
            }),
            execution_trace: None,
            research_tool: None,
            request_id: None,
            evidence: vec![],
        };
        for format in [Format::Markdown, Format::Text] {
            let report = render(
                1,
                std::slice::from_ref(&turn),
                ReportSettings {
                    format,
                    ..ReportSettings::default()
                },
            );
            assert!(report.contains("Agent 决策 2/10 轮 · 工具调用 1 次 · 达到书目检索页数上限 · 最多检索 1 页 · 每轮模型最多可见 3 条书目"));
            if format == Format::Markdown {
                assert!(report.contains("<https://doi.org/10.1234/seen>"));
                assert!(!report.contains("<https://doi.org/10.1234/invented>"));
            }
        }
    }

    #[test]
    fn exported_pubmed_links_require_a_matching_observed_pmid() {
        let observed = "https://pubmed.ncbi.nlm.nih.gov/101/";
        let other = "https://pubmed.ncbi.nlm.nih.gov/102/";
        let turn: ChatTurn = serde_json::from_value(serde_json::json!({
            "action":"research", "mode":"model", "user":"查文献", "evidence":[],
            "answer":format!("来源\n\n[1] Paper\nDOI：https://doi.org/10.1234/shared\nPMID 101 · {observed}\nPMID 105 · {observed}\nPMID 102 · {other}"),
            "source_urls":[observed,"https://doi.org/10.1234/shared"]
        })).unwrap();
        let turns = std::slice::from_ref(&turn);
        let md = render(1, turns, ReportSettings::default());
        assert!(md.contains(&format!("PMID 101 · <{observed}>")));
        assert!(md.contains("DOI：<https://doi.org/10.1234/shared>"));
        assert!(!md.contains(&format!("PMID 105 · <{observed}>")));
        assert!(!md.contains(&format!("<{other}>")));
        let txt = render(
            1,
            turns,
            ReportSettings {
                format: Format::Text,
                ..ReportSettings::default()
            },
        );
        assert!(txt.contains(&turn.answer));
    }

    #[test]
    fn exported_research_only_links_observed_catalog_record_urls() {
        let observed = "https://openlibrary.org/works/OL4617810W";
        let unobserved = "https://openlibrary.org/works/OL6420949W";
        let turn = ChatTurn {
            user: "查找图论专著".into(),
            action: Action::Research,
            mode: "model".into(),
            answer: format!("来源链接：{observed}\n来源链接：{unobserved}"),
            source_urls: vec![observed.into()],
            request_id: None,
            evidence: vec![],
            agent_run: None,
            execution_trace: None,
            research_tool: None,
        };
        let report = render(1, &[turn], ReportSettings::default());
        assert!(report.contains(&format!("<{observed}>")));
        assert!(!report.contains(&format!("<{unobserved}>")));
    }
    #[tokio::test]
    async fn report_follows_saved_options_and_exports_only_to_a_registered_folder() {
        let app = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().to_str().unwrap();
        let chat = ChatStore::new(app.path().into());
        let projects = ProjectStore::new(app.path().into());
        let turn = ChatTurn {
            source_urls: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
            user: "原始问题".into(),
            answer: "A <tag>\nDOI：https://doi.org/10.1234/a_b".into(),
            action: Action::LiteratureSearch,
            mode: "local".into(),
            request_id: None,
            evidence: vec![Evidence {
                host: "唯一采样主机".into(),
                last_success_ms: None,
                stale: true,
                status: "待采样".into(),
            }],
        };
        let turns = [turn];
        let initial = chat.read_research_setting(SECTION).await.unwrap();
        assert!(projects.write_report(path, 1, &turns, initial).is_err());
        let registered = projects.register(path, None).unwrap();
        let path = registered.path.as_str();
        let first = projects.write_report(path, 1, &turns, initial).unwrap();
        let md = std::fs::read_to_string(&first.path).unwrap();
        assert!(
            md.contains("原始问题") && md.contains("唯一采样主机") && md.contains("&lt;tag&gt;")
        );
        assert!(md.contains("<https://doi.org/10.1234/a_b>"));
        let updated = ReportSettings {
            format: Format::Text,
            include_questions: false,
            include_evidence: false,
        };
        chat.write_research_setting(SECTION, updated).await.unwrap();
        let reopened = ChatStore::new(app.path().into());
        let report = projects
            .write_report(
                path,
                1,
                &turns,
                reopened.read_research_setting(SECTION).await.unwrap(),
            )
            .unwrap();
        let txt = std::fs::read_to_string(&report.path).unwrap();
        assert!(report.path.ends_with(".txt") && first.path.ends_with(".md"));
        assert!(
            txt.contains("A <tag>") && !txt.contains("原始问题") && !txt.contains("唯一采样主机")
        );
        assert!(projects.write_report(path, 1, &[], initial).is_err());
        assert!(chat.transcript_for_export(999).await.is_err());
    }
}
