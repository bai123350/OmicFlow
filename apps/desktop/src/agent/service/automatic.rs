use super::DesktopAgent;
use crate::{
    models::{self, ModelSelection, ResearchTool},
    projects::extensions::{self, ResearchSkill},
    research::{
        extensions::ExtensionPreferences,
        paper_skills::{BuiltinSkill, AUTOMATIC_SKILLS},
        pubmed, sources, wisp_study,
    },
    servers::local_console::Source,
};
use kagent_core::{
    agent::research_loop::{
        cites_sources_in, AgentRun, Phase, ResearchOutcome, ResearchToolActivity,
        ResearchToolStatus, StopReason,
    },
    chat::ChatTurn,
};
use serde_json::{json, Value};

const MAX_SOURCE_TEXT: usize = 1400;

#[derive(Default)]
pub(super) struct Catalog {
    pubmed: bool,
    wisp_study: Option<wisp_study::Mount>,
    sources: Vec<&'static sources::Source>,
    builtin: Vec<&'static BuiltinSkill>,
    project: Vec<ResearchSkill>,
}

impl Catalog {
    pub(super) async fn load(project: Option<&str>, preferences: &ExtensionPreferences) -> Self {
        let path = project.map(str::to_owned);
        let mount = tauri::async_runtime::spawn_blocking(move || {
            wisp_study::Mount::for_project(path.as_deref())
        });
        let project = extensions::project_research_skills(project)
            .await
            .unwrap_or_default();
        Self {
            pubmed: preferences.enabled("pubmed"),
            wisp_study: mount.await.ok().and_then(Result::ok).flatten(),
            sources: sources::all()
                .filter(|source| preferences.enabled(source.id))
                .collect(),
            builtin: AUTOMATIC_SKILLS
                .iter()
                .filter(|skill| preferences.enabled(skill.name))
                .collect(),
            project,
        }
    }

    pub(super) fn publish(&self, entries: &mut Vec<Value>) {
        if self.pubmed {
            entries.extend([
                json!({"type":"mcp","name":"pubmed_search","description":"按公开主题查生命科学与医学论文题录。参数 query。"}),
                json!({"type":"mcp","name":"pubmed_abstract","description":"按用户提供的 PMID 查该论文摘要。参数 pmid。"}),
            ]);
        }
        if self.wisp_study.is_some() {
            entries.push(json!({"type":"mcp","name":"wisp_study_search",
                "description":"在本项目绑定的 WispStudy 文献库查全文命中及页码。无全文命中时查题录。参数 query。"}));
        }
        for source in &self.sources {
            entries.push(json!({"type":"mcp_source","name":source.id,
                "title":source.title,"description":source.description}));
        }
        for skill in &self.builtin {
            entries.push(
                json!({"type":"research_skill","name":skill.name,"title":skill.title,
                "description":skill.description}),
            );
        }
        for skill in &self.project {
            entries.push(
                json!({"type":"research_skill","name":format!("project:{}", skill.name),
                "description":skill.description}),
            );
        }
    }

    async fn load_skill(
        &self,
        name: &str,
        project: Option<&str>,
        preferences: &ExtensionPreferences,
        uses_mcp: bool,
    ) -> Result<(String, String), String> {
        if let Some(skill) = self.builtin.iter().find(|skill| skill.name == name) {
            if !preferences.enabled(name) {
                return Err("模型选择的科研技能已关闭。".into());
            }
            if name == "literature-evidence" && !uses_mcp {
                return Err("文献证据综述需要已挂载的文献工具查找来源。".into());
            }
            return Ok((skill.title.into(), skill.instructions.into()));
        }
        let selected = name
            .strip_prefix("project:")
            .and_then(|key| self.project.iter().find(|skill| skill.name == key))
            .ok_or("模型选择了未启用或未知的科研技能。")?;
        let instructions = extensions::load_project_research_skill(project, selected).await?;
        Ok((selected.name.clone(), instructions))
    }

    fn prepare_tool<'a>(
        &'a self,
        proposal: &'a ResearchTool,
        question: &str,
        preferences: &ExtensionPreferences,
    ) -> Result<Call<'a>, String> {
        match proposal {
            ResearchTool::PubmedSearch { query }
                if self.pubmed && preferences.enabled("pubmed") =>
            {
                validate_query(query, question)?;
                Ok(Call::PubmedSearch(pubmed::Query::new(query)?))
            }
            ResearchTool::PubmedAbstract { pmid }
                if self.pubmed && preferences.enabled("pubmed") =>
            {
                if !valid_pmid(pmid, question) {
                    return Err("自动读取 PubMed 摘要需要本轮请求给出有效的 PMID。".into());
                }
                Ok(Call::PubmedAbstract(pmid))
            }
            ResearchTool::WispStudySearch { query } => {
                let mount = self
                    .wisp_study
                    .as_ref()
                    .ok_or("当前项目没有挂载 WispStudy MCP。")?;
                validate_query(query, question)?;
                Ok(Call::WispStudy(mount, query.trim()))
            }
            ResearchTool::SourceSearch { source, query } => {
                let selected = self
                    .sources
                    .iter()
                    .copied()
                    .find(|known| known.id == source && preferences.enabled(known.id))
                    .ok_or("模型选择的科研 MCP 未挂载或已关闭。")?;
                validate_query(query, question)?;
                Ok(Call::Source(selected, query.trim()))
            }
            _ => Err("模型选择的 PubMed MCP 未开启。".into()),
        }
    }
}

fn validate_query(query: &str, question: &str) -> Result<(), String> {
    let query = query.trim();
    if !sources::public_query(query) {
        return Err("自动检索只接受简短的公开关键词，请移除目录、地址或凭据。".into());
    }
    if !question.to_lowercase().contains(&query.to_lowercase()) {
        return Err("自动检索词须直接取自本轮问题。请在问题中写出希望使用的公开关键词。".into());
    }
    Ok(())
}

fn valid_pmid(pmid: &str, question: &str) -> bool {
    (1..=9).contains(&pmid.len())
        && !pmid.starts_with('0')
        && pmid.bytes().all(|b| b.is_ascii_digit())
        && question
            .split(|c: char| !c.is_ascii_digit())
            .any(|part| part == pmid)
}

enum Call<'a> {
    PubmedSearch(pubmed::Query<'a>),
    PubmedAbstract(&'a str),
    WispStudy(&'a wisp_study::Mount, &'a str),
    Source(&'static sources::Source, &'a str),
}

impl Call<'_> {
    fn label(&self) -> &'static str {
        match self {
            Self::PubmedSearch(_) => "PubMed MCP · 查题录",
            Self::PubmedAbstract(_) => "PubMed MCP · 读摘要",
            Self::WispStudy(..) => "WispStudy MCP · 查文献库",
            Self::Source(source, _) => source.title,
        }
    }

    fn input(&self) -> String {
        match self {
            Self::PubmedAbstract(pmid) => format!("PMID · {pmid}"),
            Self::PubmedSearch(query) => query.input(),
            Self::WispStudy(_, query) | Self::Source(_, query) => {
                format!("检索词 · {query}")
            }
        }
    }

    async fn fetch(&self) -> Result<Vec<Evidence>, String> {
        match self {
            Self::PubmedSearch(query) => pubmed::search(query)
                .await
                .map(|result| result.articles.into_iter().map(Evidence::from).collect()),
            Self::PubmedAbstract(pmid) => pubmed::abstract_evidence(pmid)
                .await
                .map(|row| vec![Evidence::from(row)]),
            Self::WispStudy(mount, query) => mount.search(query).await.map(|rows| {
                rows.into_iter()
                    .map(|row| Evidence {
                        locator: match row.page {
                            Some(page) => format!("WispStudy · {} · 第 {page} 页", row.id),
                            None => format!("WispStudy · {}", row.id),
                        },
                        level: if row.text.is_some() {
                            "全文节选"
                        } else {
                            "题录"
                        },
                        title: row.title,
                        text: row.text,
                        urls: Vec::new(),
                    })
                    .collect()
            }),
            Self::Source(source, query) => {
                sources::search_mounted(source, query).await.map(|rows| {
                    rows.into_iter()
                        .map(|row| Evidence {
                            locator: format!("{} · {}", source.title, row.id),
                            level: "目录元数据",
                            title: row.title,
                            text: row.detail,
                            urls: vec![row.url],
                        })
                        .collect()
                })
            }
        }
    }
}

struct Evidence {
    locator: String,
    level: &'static str,
    title: String,
    text: Option<String>,
    urls: Vec<String>,
}

impl Evidence {
    fn console_output(&self, number: usize) -> String {
        let mut text = format!(
            "[{number}] {} · {}\n{}",
            bounded(&self.title, 500),
            self.level,
            bounded(&self.locator, 350),
        );
        for url in &self.urls {
            text.push('\n');
            text.push_str(url);
        }
        if let Some(detail) = &self.text {
            let excerpt = bounded(detail, 500);
            text.push('\n');
            text.push_str(excerpt);
            if excerpt.len() < detail.len() {
                text.push('…');
            }
        }
        text
    }
}

impl From<pubmed::Evidence> for Evidence {
    fn from(row: pubmed::Evidence) -> Self {
        Self {
            locator: format!("PMID {}", row.id),
            level: if row.text.is_some() {
                "摘要"
            } else {
                "题录"
            },
            title: row.title,
            text: row.text,
            urls: std::iter::once(row.url).chain(row.doi_url).collect(),
        }
    }
}

fn bounded(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn observations(evidence: &[Evidence]) -> Vec<Value> {
    evidence
        .iter()
        .enumerate()
        .map(|(index, row)| {
            json!({"id":index + 1,"title":bounded(&row.title, 500),"level":row.level,
                "text":row.text.as_deref().map(|text| bounded(text, MAX_SOURCE_TEXT))})
        })
        .collect()
}

fn mentions_source_identifier(answer: &str) -> bool {
    let lower = answer.to_ascii_lowercase();
    [
        "http://", "https://", "doi:", "doi：", "pmid:", "pmid：", "pmid ",
    ]
    .iter()
    .any(|term| lower.contains(term))
        || lower.match_indices("10.").any(|(start, _)| {
            let tail = &lower[start + 3..];
            let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
            (4..=9).contains(&digits) && tail.as_bytes().get(digits) == Some(&b'/')
        })
}

fn outcome(
    mut run: AgentRun,
    answer: Result<String, String>,
    evidence: Vec<Evidence>,
    skill: Option<&str>,
    research_tool: Option<ResearchToolActivity>,
) -> ResearchOutcome {
    let mut text = String::from("科研回答");
    let tool = research_tool.as_ref().map(|tool| tool.label.as_str());
    for label in [tool, skill].into_iter().flatten() {
        text.push_str(" · ");
        text.push_str(label);
    }
    text.push_str("\n\n");
    match answer {
        Ok(answer)
            if evidence.is_empty()
                || (cites_sources_in(&answer, 1..=evidence.len())
                    && !mentions_source_identifier(&answer)) =>
        {
            text.push_str(&answer);
        }
        Ok(_) => {
            run.stop_reason = StopReason::ModelError;
            text.push_str("模型回答未通过来源编号校验，以下为实际取得的资料。");
        }
        Err(error) => {
            if run.stop_reason == StopReason::Completed {
                run.stop_reason = StopReason::ModelError;
            }
            text.push_str(&error);
        }
    }
    let mut source_urls = Vec::new();
    if !evidence.is_empty() {
        text.push_str("\n\n来源");
        for (index, row) in evidence.into_iter().enumerate() {
            text.push_str(&format!(
                "\n\n[{}] {} · {}\n{}",
                index + 1,
                row.title,
                row.level,
                row.locator
            ));
            for url in row.urls {
                if url.starts_with("https://pubmed.ncbi.nlm.nih.gov/") {
                    text.push_str(" · ");
                } else if url.starts_with("https://doi.org/") {
                    text.push_str("\nDOI：");
                } else {
                    text.push_str("\n来源链接：");
                }
                text.push_str(&url);
                if !source_urls.contains(&url) {
                    source_urls.push(url);
                }
            }
        }
    }
    ResearchOutcome {
        run,
        answer: text,
        source_urls,
        research_tool,
    }
}

pub(super) fn binding(agent: &DesktopAgent<'_>, selected: &ModelSelection) -> String {
    json!([
        "automatic-research",
        agent.console.project,
        selected,
        agent.max_iterations
    ])
    .to_string()
}

pub(super) struct Request<'a> {
    pub question: &'a str,
    pub id: Option<&'a str>,
    pub revision: i64,
    pub model: &'a ModelSelection,
    pub run: AgentRun,
    pub tool: Option<ResearchTool>,
    pub skill: Option<String>,
}

pub(super) async fn execute(
    agent: &DesktopAgent<'_>,
    catalog: &Catalog,
    request: Request<'_>,
) -> Result<ChatTurn, String> {
    let Request {
        question,
        id,
        revision,
        model,
        mut run,
        tool,
        skill,
    } = request;
    let id = id.ok_or("自动科研需要有效请求编号，请重新发送。")?;
    let binding = binding(agent, model);
    let _running = agent.store.start_review(id)?;
    let (current, mut chat) = agent.store.load().await?;
    if let Some(prior) = chat.cached_review(id, &binding, question)? {
        return Ok(prior);
    }
    if current != revision {
        return Err("对话已更新，请重新发送科研请求。".into());
    }
    if run.max_iterations < 2 {
        return Err("自动科研需要至少两轮模型预算。".into());
    }
    let preferences = ExtensionPreferences::load(agent.store).await?;
    let call = tool
        .as_ref()
        .map(|proposal| catalog.prepare_tool(proposal, question, &preferences))
        .transpose()?;
    if let Some(Call::WispStudy(mount, _)) = &call {
        let project = agent.console.project.map(str::to_owned);
        let current = tauri::async_runtime::spawn_blocking(move || {
            wisp_study::Mount::for_project(project.as_deref())
        })
        .await
        .map_err(|_| "读取 WispStudy MCP 配置时中断。")??;
        if current.as_ref() != Some(*mount) {
            return Err("项目的 WispStudy 挂载已更新，请重新发送。".into());
        }
    }
    let skill = match skill {
        Some(name) => {
            let operation = agent.console.start(Source::Skill, "加载科研技能").ok();
            let result = catalog
                .load_skill(&name, agent.console.project, &preferences, call.is_some())
                .await;
            if let Some(op) = operation {
                match &result {
                    Ok((title, _)) => op.finish(Ok(&format!("已加载 {title} ({name})"))),
                    Err(error) => op.finish(Err(error)),
                }
            }
            Some(result?)
        }
        None => None,
    };
    agent.store.model_for_turn(Some(model)).await?;
    let skill_label = skill.as_ref().map(|(title, _)| title.as_str());
    let mut evidence = Vec::new();
    let mut paper = None;
    let mut research_tool = None;
    let fetched = if let Some(call) = &call {
        let op = agent.console.start(Source::Research, call.label())?;
        op.append(&call.input());
        run.tool_calls = 1;
        agent.report_progress(&run, Phase::Searching, Some(call.label()));
        let result = call.fetch().await;
        research_tool = Some(ResearchToolActivity {
            label: call.label().into(),
            status: match &result {
                Ok(rows) if rows.is_empty() => ResearchToolStatus::NoResults,
                Ok(_) => ResearchToolStatus::Succeeded,
                Err(_) => ResearchToolStatus::Failed,
            },
        });
        match result {
            Ok(rows) if rows.is_empty() => {
                run.stop_reason = StopReason::EvidenceExhausted;
                let message = match call {
                    Call::PubmedSearch(query) => query.empty_message(),
                    _ => "文献工具没有返回匹配资料。".into(),
                };
                op.no_results(&message);
                Err(message)
            }
            Ok(rows) => {
                op.append(&format!("取得 {} 条资料", rows.len()));
                for (index, row) in rows.iter().enumerate() {
                    op.append(&row.console_output(index + 1));
                }
                op.finish(Ok(""));
                if matches!(call, Call::PubmedAbstract(_)) {
                    let row = &rows[0];
                    paper = row
                        .text
                        .as_ref()
                        .map(|text| format!("{}\n{}\n\n{text}", row.title, row.locator));
                }
                evidence = rows;
                Ok(())
            }
            Err(error) => {
                op.finish(Err(&error));
                run.stop_reason = StopReason::ToolError;
                Err(error)
            }
        }
    } else {
        Ok(())
    };
    let answer = match fetched {
        Ok(()) => match agent.store.model_for_turn(Some(model)).await {
            Ok(_) => {
                let context = json!({"observations":observations(&evidence),
                        "skill_instructions":skill.as_ref().map(|(_, instructions)| instructions)});
                models::answer_research(question, context, model, || {
                    run.iterations = 2;
                    agent.report_progress(&run, Phase::Thinking, None);
                })
                .await
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    let turn = chat.record_paper_reading(
        id,
        binding,
        question,
        outcome(run, answer, evidence, skill_label, research_tool),
    );
    if let Some(paper) = paper {
        chat.remember_paper_source(agent.console.project, paper);
    }
    agent.store.save(revision, chat).await?;
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::agent::research_loop::AgentSettings;

    #[test]
    fn automatic_search_arguments_cannot_include_local_paths_or_invent_a_pmid() {
        assert!(validate_query(
            "graph classification benchmark",
            "找 Graph classification benchmark 的论文"
        )
        .is_ok());
        for query in [
            "/private/lab data",
            "C:\\lab\\notes",
            "send to a@example.org",
            "https://example.org/patient",
        ] {
            assert!(validate_query(query, query).is_err(), "{query}");
        }
        assert!(validate_query("private cohort", "找 public sleep studies").is_err());
        assert!(valid_pmid(
            "33241247",
            "PMID 33241247 的摘要怎样描述研究方法？"
        ));
        assert!(!valid_pmid(
            "3324124",
            "PMID 33241247 的摘要怎样描述研究方法？"
        ));
        assert!(!valid_pmid("33241247", "帮我找几篇论文"));
    }

    #[test]
    fn synthesis_only_links_observed_sources_and_preserves_them_on_bad_citations() {
        let row = || Evidence {
            locator: "PMID 33241247".into(),
            level: "题录",
            title: "Graph benchmarks".into(),
            text: None,
            urls: vec!["https://pubmed.ncbi.nlm.nih.gov/33241247/".into()],
        };
        let run = AgentRun::single_decision(AgentSettings::default());
        let tool = ResearchToolActivity {
            label: "PubMed MCP".into(),
            status: ResearchToolStatus::Succeeded,
        };
        let result = outcome(
            run,
            Ok("从题录可见该文涉及图基准 [1]。".into()),
            vec![row()],
            Some("文献证据综述"),
            Some(tool.clone()),
        );
        assert_eq!(result.run.stop_reason, StopReason::Completed);
        assert!(result
            .answer
            .contains("PMID 33241247 · https://pubmed.ncbi.nlm.nih.gov/33241247/"));
        assert_eq!(result.source_urls.len(), 1);
        for invalid in ["未验证的结论 [2]。", "未验证的结论 [1] doi 10.9999/fake。"] {
            let result = outcome(
                run,
                Ok(invalid.into()),
                vec![row()],
                None,
                Some(tool.clone()),
            );
            assert_eq!(result.run.stop_reason, StopReason::ModelError);
            assert!(!result.answer.contains("未验证的结论"));
            assert_eq!(result.source_urls.len(), 1);
            assert_eq!(result.research_tool, Some(tool.clone()));
        }
    }

    #[tokio::test]
    async fn only_advertised_and_still_enabled_source_profiles_can_be_selected() {
        let temp = tempfile::tempdir().unwrap();
        let store = crate::storage::chat::ChatStore::new(temp.path().into());
        let prefs = ExtensionPreferences::load(&store).await.unwrap();
        let catalog = Catalog::load(None, &prefs).await;
        let mut entries = Vec::new();
        catalog.publish(&mut entries);
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry["type"] == "mcp_source")
                .count(),
            11
        );
        let query = "graph classification";
        let proposal = ResearchTool::SourceSearch {
            source: "datacite".into(),
            query: query.into(),
        };
        assert!(
            matches!(catalog.prepare_tool(&proposal, query, &prefs), Ok(Call::Source(source, _)) if source.id == "datacite")
        );
        let prefs = ExtensionPreferences::set(&store, "datacite", false)
            .await
            .unwrap();
        assert!(catalog.prepare_tool(&proposal, query, &prefs).is_err());
        let unknown = ResearchTool::SourceSearch {
            source: "https://localhost/papers".into(),
            query: query.into(),
        };
        assert!(catalog.prepare_tool(&unknown, query, &prefs).is_err());
    }
}
