use super::DesktopAgent;
use crate::{
    models::{self, ModelSelection, ResearchTool},
    projects::extensions::{self, ResearchSkill},
    research::{
        byte_prefix as bounded, citation_evidence, custom_mcp,
        extensions::ExtensionPreferences,
        paper_skills::{BuiltinSkill, AUTOMATIC_SKILLS},
        publication_years::{local_today, PublicationYears},
        pubmed, sources, wisp_study,
    },
    servers::local_console::Source,
};
use chrono::NaiveDate;
use kagent_core::{
    agent::research_loop::{
        cites_known_sources, AgentRun, DatabaseSearch, Phase, ResearchOutcome,
        ResearchToolActivity, ResearchToolStatus, SearchKind, SearchStatus, SourceProviders,
        StopReason, SynthesisSource, WispStudyLocation,
    },
    chat::ChatTurn,
};
use serde::Deserialize;
use serde_json::{json, Value};

mod checkpoint;
mod citations;
mod claim_review;
mod comparison;
mod continuation;
pub(super) mod datasets;
mod followup;
mod followup_intent;
mod preflight;
use crate::research::coverage;
pub(crate) use continuation::ContinuationIntent;
pub(super) use continuation::{include_numbered_abstract, try_continue};
pub(super) use followup::try_summarize;
mod relevance;
mod retrieval;
mod retrieval_progress;
mod subquestions;
mod synthesis_evidence;
use continuation::{Checkpoint, Origin, SearchState};
use retrieval::{Page, Retrieved};
use retrieval_progress::RetrievalProgress;

const MAX_SOURCE_TEXT: usize = 1400;

#[derive(Default)]
pub(super) struct Catalog {
    pubmed: bool,
    wisp_study: Option<wisp_study::Mount>,
    sources: Vec<&'static sources::Source>,
    custom: Vec<custom_mcp::Approved>,
    builtin: Vec<&'static BuiltinSkill>,
    project: Vec<ResearchSkill>,
    installed: Vec<extensions::packages::ActiveSkill>,
}

impl Catalog {
    pub(super) fn known_pubmed_request(&self, question: &str) -> Option<models::ChatDecision> {
        if !self.pubmed
            || self.wisp_study.is_some()
            || !self.project.is_empty()
            || !self.installed.is_empty()
            || !self.custom.is_empty()
        {
            return None;
        }
        let (topic, survey) = pubmed::known_literature_request(question)?;
        Some(models::ChatDecision::Research {
            tool: Some(ResearchTool::PubmedSearch {
                query: topic.to_owned(),
                include_abstracts: false,
                count: None,
            }),
            skill: None,
            survey,
            secondary_index: None,
            subquestions: Vec::new(),
        })
    }

    pub(super) async fn load(
        project: Option<&str>,
        preferences: &ExtensionPreferences,
        store: &crate::storage::chat::ChatStore,
    ) -> Self {
        let path = project.map(str::to_owned);
        let mount = tauri::async_runtime::spawn_blocking(move || {
            wisp_study::Mount::for_project(path.as_deref())
        });
        let installed = extensions::packages::active(store, project)
            .await
            .unwrap_or_default();
        let custom = custom_mcp::active(store, project).await.unwrap_or_default();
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
            installed,
            custom,
        }
    }

    pub(super) fn publish(&self, entries: &mut Vec<Value>, years: PublicationYears) {
        if self.pubmed {
            entries.push(json!({"type":"mcp","name":"pubmed_search","supports_paging":true,"comparison_index":"pubmed","description":"按公开主题查生命科学与医学论文题录，可继续取下一批。参数 query，可选 count 指定首批 1–5 篇，include_abstracts 允许从检索结果选读摘要。"}));
            if !years.is_restricted() {
                entries.push(json!({"type":"mcp","name":"pubmed_abstract","description":"按用户提供的 PMID 查该论文摘要。参数 pmid。"}));
            }
        }
        if !years.is_restricted() && self.wisp_study.is_some() {
            entries.push(json!({"type":"mcp","name":"wisp_study_search","supports_paging":false,
                "description":"在本项目绑定的 WispStudy 文献库查全文命中及页码。无全文命中时查题录。参数 query。"}));
        }
        for source in self
            .sources
            .iter()
            .filter(|source| !years.is_restricted() || sources::supports_publication_years(source))
        {
            let mut entry = json!({"type":"mcp_source","name":source.id,
                "title":source.title,"description":source.description,"supports_paging":sources::supports_paging(source)});
            if comparison::is_paper_index(source.id) {
                entry["comparison_index"] = source.id.into();
            }
            entries.push(entry);
        }
        if !years.is_restricted() {
            for tool in &self.custom {
                entries.push(json!({"type":"mcp_source","name":tool.source,"title":tool.title,
                    "supports_paging":false,"description":"此项目已授权的科研目录。只提交本轮问题中的公开检索关键词。"}));
            }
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
        for skill in &self.installed {
            entries.push(
                json!({"type":"research_skill","name":skill.name,"description":skill.description}),
            );
        }
    }

    async fn load_skill(
        &self,
        name: &str,
        project: Option<&str>,
        preferences: &ExtensionPreferences,
        uses_mcp: bool,
        store: &crate::storage::chat::ChatStore,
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
        if let Some(skill) = self.installed.iter().find(|skill| skill.name == name) {
            return extensions::packages::instructions(store, project, skill).await;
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
        requested_on: NaiveDate,
    ) -> Result<Call<'a>, String> {
        let years = PublicationYears::from_question_on(question, requested_on)?;
        match proposal {
            ResearchTool::PubmedSearch {
                query,
                count,
                include_abstracts,
            } if self.pubmed && preferences.enabled("pubmed") => {
                validate_query(query, question)?;
                let count = count.unwrap_or(pubmed::PAGE_SIZE);
                if !(1..=pubmed::PAGE_SIZE).contains(&count) {
                    return Err("PubMed 每批可读取 1 至 5 篇。".into());
                }
                let mut pages = pubmed::SearchPages::new(pubmed::Query::new(query)?)
                    .with_publication_years(years);
                if *include_abstracts {
                    pages.enable_abstracts();
                }
                Ok(Call::PubmedSearch(pages, count))
            }
            ResearchTool::PubmedAbstract { pmid }
                if self.pubmed && preferences.enabled("pubmed") =>
            {
                if years.is_restricted() {
                    return Err(format!("按 PMID 读取摘要无法限定{}。", years.label()));
                }
                if !valid_pmid(pmid, question) {
                    return Err("自动读取 PubMed 摘要需要本轮请求给出有效的 PMID。".into());
                }
                Ok(Call::PubmedAbstract(pmid))
            }
            ResearchTool::WispStudySearch { query } => {
                if years.is_restricted() {
                    return Err(format!("WispStudy 文献库无法限定{}。", years.label()));
                }
                let mount = self
                    .wisp_study
                    .as_ref()
                    .ok_or("当前项目没有挂载 WispStudy MCP。")?;
                validate_query(query, question)?;
                Ok(Call::WispStudy(mount, query.trim()))
            }
            ResearchTool::SourceSearch { source, query } => {
                if let Some(tool) = self.custom.iter().find(|tool| &tool.source == source) {
                    if years.is_restricted() {
                        return Err(format!("{} 无法限定{}。", tool.title, years.label()));
                    }
                    validate_query(query, question)?;
                    return Ok(Call::Custom(tool, query.trim()));
                }
                let selected = self
                    .sources
                    .iter()
                    .copied()
                    .find(|known| known.id == source && preferences.enabled(known.id))
                    .ok_or("模型选择的科研 MCP 未挂载或已关闭。")?;
                validate_query(query, question)?;
                if years.is_restricted() && !sources::supports_publication_years(selected) {
                    return Err(format!("{} 无法限定{}。", selected.title, years.label()));
                }
                Ok(Call::Source(selected, query.trim(), years))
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
    PubmedSearch(pubmed::SearchPages<'a>, usize),
    PubmedAbstract(&'a str),
    PubmedBibliography(&'a str),
    WispStudy(&'a wisp_study::Mount, &'a str),
    Custom(&'a custom_mcp::Approved, &'a str),
    Source(&'static sources::Source, &'a str, PublicationYears),
}

impl<'a> Call<'a> {
    fn topic_database(&self) -> Option<(&'a str, &'a str)> {
        match self {
            Self::PubmedSearch(..) => Some(("pubmed", "PubMed")),
            Self::Source(source, ..) => Some((source.id, source.title)),
            Self::WispStudy(..) => Some(("wisp-study", "WispStudy")),
            Self::Custom(tool, _) => Some((&tool.source, &tool.title)),
            Self::PubmedAbstract(_) | Self::PubmedBibliography(_) => None,
        }
    }

    fn publication_years(&self) -> PublicationYears {
        match self {
            Self::PubmedSearch(pages, _) => pages.publication_years(),
            Self::Source(_, _, years) => *years,
            _ => PublicationYears::default(),
        }
    }

    fn label(&self) -> &'a str {
        match self {
            Self::PubmedSearch(..) | Self::PubmedBibliography(_) => "PubMed MCP · 查题录",
            Self::PubmedAbstract(_) => "PubMed MCP · 读摘要",
            Self::WispStudy(..) => "WispStudy MCP · 查文献库",
            Self::Source(source, ..) => source.title,
            Self::Custom(tool, _) => &tool.title,
        }
    }

    fn input(&self) -> String {
        let mut input = match self {
            Self::PubmedAbstract(pmid) | Self::PubmedBibliography(pmid) => format!("PMID · {pmid}"),
            Self::PubmedSearch(pages, _) => pages.query().input(),
            Self::WispStudy(_, query) | Self::Source(_, query, _) | Self::Custom(_, query) => {
                format!("检索词 · {query}")
            }
        };
        let years = self.publication_years();
        if let Some(description) = years.description() {
            input.push_str(&format!("\n{} · {description}", years.label()));
        }
        input
    }

    async fn recheck_source(&self, agent: &DesktopAgent<'_>) -> Result<(), String> {
        let source_id = match self {
            Self::PubmedSearch(..) => "pubmed",
            Self::Source(source, ..) => source.id,
            _ => return Err("该工具没有下一批文献。".into()),
        };
        if !ExtensionPreferences::load(agent.store)
            .await?
            .enabled(source_id)
        {
            return Err("该科研 MCP 已关闭，已停止翻页。".into());
        }
        Ok(())
    }

    async fn fetch(
        &mut self,
        page_index: u32,
        count: usize,
        report: impl FnOnce(&str),
    ) -> Result<Page, String> {
        match self {
            Self::PubmedSearch(pages, _) => {
                let result = pages.next_with_retry(count, report).await?;
                Ok(Page {
                    arxiv_abstracts: Default::default(),
                    records: result.articles.into_iter().map(Evidence::from).collect(),
                    total: Some(result.total),
                    has_more: result.has_more,
                })
            }
            Self::PubmedAbstract(pmid) => pubmed::abstract_evidence(pmid)
                .await
                .map(|row| Page::single(vec![Evidence::from(row)])),
            Self::PubmedBibliography(pmid) => pubmed::bibliography_evidence(pmid)
                .await
                .map(|row| Page::single(vec![Evidence::from(row)])),
            Self::WispStudy(mount, query) => mount.search(query).await.map(|rows| {
                Page::single(
                    rows.into_iter()
                        .map(|row| Evidence {
                            providers: vec!["wisp-study".into()],
                            bibliography: Default::default(),
                            wisp_study: row.page.map(|page| WispStudyLocation {
                                library_id: mount.library_id().into(),
                                paper_id: row.id.clone(),
                                page,
                            }),
                            identity_urls: Vec::new(),
                            pmid: None,
                            locator: match row.page {
                                Some(page) => format!("WispStudy · {} · 第 {page} 页", row.id),
                                None => format!("WispStudy · {}", row.id),
                            },
                            level: if row.text.is_some() {
                                "全文节选"
                            } else {
                                "题录"
                            }
                            .into(),
                            title: row.title,
                            text: row.text,
                            urls: Vec::new(),
                        })
                        .collect(),
                )
            }),
            Self::Custom(tool, query) => {
                let rows = Box::pin(tool.search(query)).await?;
                Ok(Page::single(
                    rows.into_iter()
                        .enumerate()
                        .map(|(index, row)| Evidence {
                            providers: vec![tool.source.clone()],
                            bibliography: Default::default(),
                            wisp_study: None,
                            identity_urls: Vec::new(),
                            pmid: None,
                            locator: format!("{} · {}", tool.title, index + 1),
                            level: if row.is_abstract {
                                "摘要"
                            } else {
                                "目录元数据"
                            }
                            .into(),
                            title: row.title,
                            text: row.excerpt,
                            urls: row.url.into_iter().collect(),
                        })
                        .collect(),
                ))
            }
            Self::Source(source, query, years) => {
                sources::search_mounted_page_in_years(source, query, page_index, *years)
                    .await
                    .map(|page| {
                        if page.excluded_retracted > 0 {
                            report(&format!(
                                "本批排除了 {} 条 OpenAlex 标记为已撤稿的记录。",
                                page.excluded_retracted
                            ));
                        }
                        Page {
                            arxiv_abstracts: page.arxiv_abstracts,
                            total: page.total,
                            has_more: page.has_more,
                            records: page
                                .records
                                .into_iter()
                                .map(|row| Evidence {
                                    providers: vec![source.id.into()],
                                    bibliography: Default::default(),
                                    wisp_study: None,
                                    identity_urls: row.identity_urls,
                                    pmid: None,
                                    locator: format!("{} · {}", source.title, row.id),
                                    level: "目录元数据".into(),
                                    title: row.title,
                                    text: row.detail,
                                    urls: vec![row.url],
                                })
                                .collect(),
                        }
                    })
            }
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Evidence {
    #[serde(
        default,
        skip_serializing_if = "pubmed::BibliographicMetadata::is_empty"
    )]
    bibliography: pubmed::BibliographicMetadata,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    identity_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    providers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wisp_study: Option<WispStudyLocation>,
    pmid: Option<String>,
    locator: String,
    level: String,
    title: String,
    text: Option<String>,
    urls: Vec<String>,
}

impl Evidence {
    fn record_provider(&mut self, provider: &str) {
        if !self.providers.iter().any(|known| known == provider) {
            self.providers.push(provider.to_owned());
        }
    }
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
        self.append_bibliography(&mut text);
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

    fn append_bibliography(&self, text: &mut String) {
        if !self.bibliography.is_empty() {
            text.push('\n');
            text.push_str(&self.bibliography.display());
        }
    }
}

fn capture_source_evidence(fetched: &mut Retrieved, project: Option<&str>) {
    let Some(tool) = &mut fetched.research_tool else {
        return;
    };
    tool.source_evidence = citation_evidence::receipt(
        project,
        fetched.evidence.iter().enumerate().map(|(i, row)| {
            let mut item = citation_evidence::observed(
                i + 1,
                &row.title,
                citation_evidence::level(&row.level),
                row.text.as_deref(),
            );
            item.wisp_study.clone_from(&row.wisp_study);
            item.page = row.wisp_study.as_ref().map(|location| location.page);
            item
        }),
    );
}

impl From<pubmed::Evidence> for Evidence {
    fn from(row: pubmed::Evidence) -> Self {
        Self {
            bibliography: row.bibliography,
            wisp_study: None,
            providers: vec!["pubmed".into()],
            identity_urls: Vec::new(),
            locator: format!("PMID {}", row.id),
            pmid: Some(row.id),
            level: if row.text.is_some() {
                "摘要"
            } else {
                "题录"
            }
            .into(),
            title: row.title,
            text: row.text,
            urls: std::iter::once(row.url).chain(row.doi_url).collect(),
        }
    }
}

fn source_excerpt<'a>(text: &'a str, level: &str, max: usize) -> std::borrow::Cow<'a, str> {
    if level == "摘要" {
        pubmed::abstract_within_bytes(text, max)
    } else {
        bounded(text, max).into()
    }
}

enum ObservationWindow<'a> {
    Review(&'a [usize]),
    Synthesis(&'a [usize]),
    Selection(&'a [usize]),
}

fn observations(
    evidence: &[Evidence],
    limit: Option<u32>,
    question: &str,
    skill: Option<&str>,
    purpose: ObservationWindow<'_>,
    relations: &[kagent_core::agent::research_loop::SourceRelation],
) -> Vec<Value> {
    // The provider embeds these fields as JSON inside a message string.
    let overhead = json!(json!([question, skill]).to_string())
        .to_string()
        .len();
    let synthesis = !matches!(purpose, ObservationWindow::Review(_));
    let (priority_ids, extra_bytes) = match purpose {
        ObservationWindow::Review(kept) => (&[][..], json!(kept).to_string().len()),
        ObservationWindow::Synthesis(kept) | ObservationWindow::Selection(kept) => (kept, 0),
    };
    let mut remaining = models::MAX_REQUEST_BYTES.saturating_sub(4096 + overhead + extra_bytes);
    let mut window = Vec::new();
    let kept: std::collections::HashSet<_> = priority_ids.iter().copied().collect();
    let remaining_ids =
        if matches!(purpose, ObservationWindow::Selection(_)) || kept.len() == evidence.len() {
            Vec::new()
        } else if synthesis {
            relevance::ordered(evidence, question, None)
        } else {
            (1..=evidence.len()).rev().collect()
        };
    let ordered = priority_ids
        .iter()
        .copied()
        .chain(remaining_ids.into_iter().filter(|id| !kept.contains(id)));
    for id in ordered {
        if window.len() >= limit.map_or(usize::MAX, |n| n as usize) {
            break;
        }
        let row = &evidence[id - 1];
        let excerpt = row
            .text
            .as_deref()
            .map(|text| source_excerpt(text, &row.level, MAX_SOURCE_TEXT));
        let mut observation =
            json!({"id":id,"title":bounded(&row.title, 500),"level":row.level,"text":excerpt});
        if !row.bibliography.is_empty() {
            observation["bibliography"] = json!(row.bibliography);
        }
        if !row.providers.is_empty() {
            observation["providers"] = json!(row.providers);
        }
        if excerpt.as_deref() != row.text.as_deref()
            || (row.level == "摘要"
                && excerpt
                    .as_deref()
                    .is_some_and(|text| text.contains(pubmed::ABSTRACT_GAP)))
        {
            observation["text_truncated"] = true.into();
        }
        let mut size = json!(observation.to_string()).to_string().len() + 1;
        if !synthesis {
            size += citations::candidate_request_bytes(row, id);
            size += id.to_string().len() + 1;
        }
        let Some(left) = remaining.checked_sub(size) else {
            continue;
        };
        remaining = left;
        window.push(observation);
    }
    if !relations.is_empty() {
        let visible: std::collections::HashSet<_> =
            window.iter().filter_map(|row| row["id"].as_u64()).collect();
        for row in &mut window {
            let incoming: Vec<_> = relations
                .iter()
                .filter(|edge| {
                    row["id"].as_u64() == Some(edge.related as u64)
                        && visible.contains(&(edge.seed as u64))
                })
                .collect();
            if incoming.is_empty() {
                continue;
            }
            // Both endpoints need their paper in this request. Give the papers
            // first use of the byte budget and add their links in the space left.
            let links = json!(incoming);
            let size = json!(json!({"source_relations":links}).to_string())
                .to_string()
                .len();
            if let Some(left) = remaining.checked_sub(size) {
                row["source_relations"] = links;
                remaining = left;
            }
        }
    }
    window.sort_unstable_by_key(|row| row["id"].as_u64());
    window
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

enum SynthesisFailure {
    InvalidCitation,
    MissingReadableCitation,
    InconsistentRetrieval,
}

#[derive(Clone, Copy, Default)]
struct SynthesisChecks {
    require_readable_citation: bool,
    progress: Option<RetrievalProgress>,
}

impl SynthesisFailure {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidCitation => "模型回答未通过来源编号校验，以下为实际取得的资料。",
            Self::InconsistentRetrieval => {
                "模型对检索进度的说明与书目记录不一致，以下为已核对的来源。"
            }
            Self::MissingReadableCitation => {
                "模型回答未引用已读取的摘要或全文节选，以下为实际取得的资料。"
            }
        }
    }

    fn feedback(self) -> &'static str {
        match self {
            Self::InvalidCitation => "上一次引用校验失败。请依据 observations 重新回答，仅使用其中的编号，每条引文写为独立的 [数字]。省略原始 DOI、PMID 和网址。",
            Self::InconsistentRetrieval => "请按 retrieval_progress 的实际新增数量和编号，结合 observations 中本轮新增的可见材料重新作答。可以说明摘要、全文或数据库覆盖范围的限制。",
            Self::MissingReadableCitation => "上一次回答缺少摘要或全文节选的引文。请依据 observations 重新回答，为研究发现引用标为摘要或全文节选的资料，每条引文写为独立的 [数字]。题录只支持书目信息。",
        }
    }
}

fn validate_synthesis(
    answer: &str,
    visible: &[SynthesisSource],
    checks: SynthesisChecks,
) -> Result<(), SynthesisFailure> {
    if checks
        .progress
        .is_some_and(|progress| progress.conflicts_with(answer))
    {
        return Err(SynthesisFailure::InconsistentRetrieval);
    }
    let cited_readable_source = std::cell::Cell::new(false);
    let known_sources = cites_known_sources(answer, |id| {
        let Some(source) = visible.iter().find(|source| source.id == id) else {
            return false;
        };
        if matches!(source.level.as_str(), "摘要" | "全文节选") {
            cited_readable_source.set(true);
        }
        true
    });
    if !known_sources || mentions_source_identifier(answer) {
        return Err(SynthesisFailure::InvalidCitation);
    }
    if checks.require_readable_citation && !cited_readable_source.get() {
        return Err(SynthesisFailure::MissingReadableCitation);
    }
    Ok(())
}

async fn synthesize(
    agent: &DesktopAgent<'_>,
    question: &str,
    mut context: Value,
    model: &ModelSelection,
    run: &mut AgentRun,
    visible: &[SynthesisSource],
    checks: SynthesisChecks,
) -> Result<Delivery, String> {
    let mut correcting = false;
    let mut retried_server_error = false;
    loop {
        agent.store.model_for_turn(Some(model)).await?;
        let response = models::answer_research(question, context.clone(), model, || {
            run.iterations += 1;
            agent.report_progress(run, Phase::Thinking, None);
        })
        .await;
        let answer = match response {
            Ok(answer) => answer,
            Err(error)
                if error.transient_server_error()
                    && !retried_server_error
                    && run.iterations < run.max_iterations =>
            {
                retried_server_error = true;
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if !visible.is_empty() {
            if let Err(failure) = validate_synthesis(&answer.answer, visible, checks) {
                if correcting || run.iterations >= run.max_iterations {
                    run.stop_reason = StopReason::ModelError;
                    return Err(failure.message().into());
                }
                // Retry from the same evidence without feeding the rejected draft back.
                context["citation_feedback"] = json!(failure.feedback());
                correcting = true;
                continue;
            }
        }
        return Ok(Delivery::Model(answer, context["observations"].take()));
    }
}

enum Delivery {
    Model(models::ResearchAnswer, Value),
    Datasets(String),
    Bibliography,
    SavedBibliography,
    Checkpoint(ContinuationIntent),
}

fn outcome(
    run: AgentRun,
    answer: Result<Delivery, String>,
    fetched: Retrieved,
    skill: Option<&str>,
    visible: Vec<SynthesisSource>,
    checks: SynthesisChecks,
) -> ResearchOutcome {
    outcome_for_selection(run, answer, fetched, skill, visible, checks, None)
}

fn outcome_for_selection(
    mut run: AgentRun,
    answer: Result<Delivery, String>,
    fetched: Retrieved,
    skill: Option<&str>,
    visible: Vec<SynthesisSource>,
    checks: SynthesisChecks,
    selected: Option<&[usize]>,
) -> ResearchOutcome {
    let Retrieved {
        evidence,
        mut research_tool,
        note,
        ..
    } = fetched;
    // Stopping describes this delivery only. The continuation checkpoint keeps
    // the retrieval status of the evidence already obtained.
    if run.stop_reason == StopReason::UserStopped {
        if let Some(activity) = &mut research_tool {
            activity.status = ResearchToolStatus::Stopped;
        }
    }
    let mut text = String::from("科研回答");
    let tool = research_tool.as_ref().map(|tool| tool.label.as_str());
    for label in [tool, skill].into_iter().flatten() {
        text.push_str(" · ");
        text.push_str(label);
    }
    text.push_str("\n\n");
    if let Some(progress) = checks.progress.filter(|progress| progress.previous > 0) {
        text.push_str(&progress.summary());
        text.push_str("\n\n");
    }
    let mut excerpt_slots = 0;
    match answer {
        Ok(Delivery::Checkpoint(intent)) => {
            text.push_str(&format!("检索进度已保存，共 {} 条题录。", evidence.len()));
            text.push_str(intent.instruction());
        }
        Ok(Delivery::Bibliography) => {
            text.push_str(&format!("本次收录 {} 条题录。", evidence.len()))
        }
        Ok(Delivery::Datasets(summary)) => text.push_str(&summary),
        Ok(Delivery::SavedBibliography) => {
            text.push_str(&format!(
                "已按原编号整理 {} 条已保存的文献来源。",
                selected.map_or(evidence.len(), <[usize]>::len)
            ));
            excerpt_slots = 3;
        }
        Ok(Delivery::Model(answer, _)) if evidence.is_empty() => text.push_str(&answer.answer),
        Ok(Delivery::Model(answer, observations)) => {
            match validate_synthesis(&answer.answer, &visible, checks) {
                Ok(()) => {
                    if let Some(activity) = &mut research_tool {
                        if let Some(receipt) = &mut activity.source_evidence {
                            receipt.claims = claim_review::verify(&answer, &observations, receipt);
                        }
                        activity.synthesis_sources = Some(visible);
                    }
                    text.push_str(&answer.answer);
                }
                Err(failure) => {
                    run.stop_reason = StopReason::ModelError;
                    text.push_str(failure.message());
                    excerpt_slots = 3;
                }
            }
        }
        Err(error) => {
            if run.stop_reason == StopReason::Completed {
                run.stop_reason = StopReason::ModelError;
            }
            if run.stop_reason != StopReason::UserStopped {
                excerpt_slots = 3;
            }
            text.push_str(&error);
        }
    }
    if let Some(note) = note {
        text.push_str("\n\n");
        text.push_str(&note);
    }
    let mut source_urls = Vec::new();
    if !evidence.is_empty() {
        text.push_str("\n\n来源");
        for (index, row) in evidence.into_iter().enumerate() {
            if selected.is_some_and(|ids| !ids.contains(&(index + 1))) {
                continue;
            }
            text.push_str(&format!(
                "\n\n[{}] {} · {}\n{}",
                index + 1,
                row.title,
                row.level,
                row.locator
            ));
            for (url_index, url) in row.urls.iter().enumerate() {
                if let Some(pmid) = pubmed::id_from_url(url) {
                    let label = format!("PMID {pmid}");
                    if url_index != 0 || row.locator != label {
                        text.push('\n');
                        text.push_str(&label);
                    }
                    text.push_str(" · ");
                } else if url.starts_with("https://doi.org/") {
                    text.push_str("\nDOI：");
                } else {
                    text.push_str("\n来源链接：");
                }
                text.push_str(url);
                if !source_urls.contains(url) {
                    source_urls.push(url.clone());
                }
            }
            row.append_bibliography(&mut text);
            if excerpt_slots > 0 && matches!(row.level.as_str(), "摘要" | "全文节选") {
                if let Some(raw) = row.text.as_deref().filter(|text| !text.trim().is_empty()) {
                    let excerpt = source_excerpt(raw, &row.level, 500);
                    text.push_str("\n原文节选 · ");
                    text.push_str(&excerpt.split_whitespace().collect::<Vec<_>>().join(" "));
                    if row.level != "摘要" && excerpt.len() < raw.len() {
                        text.push('…');
                    }
                    excerpt_slots -= 1;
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
    pub survey: bool,
    pub secondary_index: Option<String>,
    pub subquestions: Vec<String>,
    pub resume: Option<Checkpoint>,
    pub dataset_plan: Option<datasets::Plan>,
    pub continue_from: Option<&'a str>,
    pub requested_on: NaiveDate,
}

fn single_source_tool(
    required: &str,
    proposal: ResearchTool,
    survey: bool,
) -> Result<ResearchTool, String> {
    let query = match proposal {
        ResearchTool::PubmedSearch { .. } | ResearchTool::PubmedAbstract { .. } if required == "pubmed" => return Ok(proposal),
        ResearchTool::WispStudySearch { .. } if required == "wisp-study" => return Ok(proposal),
        ResearchTool::PubmedAbstract { .. } => return Err(format!("本次限定 {required}，模型选择了按 PMID 读取 PubMed 摘要。请提供要在指定来源检索的主题。")),
        ResearchTool::PubmedSearch { query, .. } | ResearchTool::WispStudySearch { query }
        | ResearchTool::SourceSearch { query, .. } => query,
    };
    Ok(match required {
        "pubmed" => ResearchTool::PubmedSearch {
            query,
            count: None,
            include_abstracts: survey,
        },
        "wisp-study" => ResearchTool::WispStudySearch { query },
        id => ResearchTool::SourceSearch {
            source: id.to_owned(),
            query,
        },
    })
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
        survey,
        secondary_index,
        subquestions,
        resume,
        dataset_plan,
        continue_from,
        requested_on,
    } = request;
    let id = id.ok_or("自动科研需要有效请求编号，请重新发送。")?;
    let binding = continuation::request_binding(agent, model, continue_from);
    let running = agent.store.start_review(id)?;
    let (current, mut chat) = agent.store.load().await?;
    if let Some(prior) = chat.cached_review(id, &binding, question)? {
        return Ok(prior);
    }
    if current != revision {
        return Err("对话已更新，请重新发送科研请求。".into());
    }
    let preferences = ExtensionPreferences::load(agent.store).await?;
    let (saved_origin, mut state) = match resume {
        Some(Checkpoint { origin, state }) => (Some(origin), state),
        None => (None, SearchState::default()),
    };
    let resuming = saved_origin.is_some();
    let primary_enabled = saved_origin
        .as_ref()
        .is_none_or(|origin| preferences.enabled(&origin.source));
    let retry_secondary = state.progress.failed_secondary_first_page();
    if let Some(comparison) = state.progress.comparison.as_mut() {
        comparison.prepare_resume(&preferences, retry_secondary);
    }
    let resume_saved_evidence = state.resume_abstracts_only() || state.pending_delivery;
    let mut interrupted_step = saved_origin
        .as_ref()
        .filter(|_| resume_saved_evidence)
        .and_then(|origin| state.next_intent(&origin.question));
    if !resuming && dataset_plan.is_none() {
        if let Some(cap) = coverage::requested_page_cap(question) {
            run.max_search_pages =
                Some(run.max_search_pages.map_or(cap, |current| current.min(cap)));
        }
        if let Some(message) = preflight::check(
            question,
            tool.as_ref(),
            &subquestions,
            &preferences,
            requested_on,
            run.max_search_pages,
        )? {
            let turn = chat.apply(
                kagent_core::chat::Plan {
                    action: kagent_core::chat::Action::Clarify,
                    host: None,
                    metric: None,
                    order: None,
                    message: Some(message),
                },
                question,
                &Default::default(),
                "local",
            )?;
            use kagent_core::agent::AgentServices;
            chat.bind_latest_dialogue(agent.dialogue_scope(question));
            agent.store.save(revision, chat).await?;
            return Ok(turn);
        }
    }
    let required = coverage::only_source(question);
    let pair = if resuming || required.is_some() {
        None
    } else {
        comparison::requested_indexes(question, tool.as_ref(), &preferences, requested_on)?
    };
    let tool = match (required.or_else(|| pair.map(|[primary, _]| primary)), tool) {
        (Some(source), Some(proposal)) => Some(single_source_tool(source, proposal, survey)?),
        (_, proposal) => proposal,
    };
    let mut call = match &saved_origin {
        Some(origin) => Some(origin.restore(&state, catalog)?),
        None => tool
            .as_ref()
            .map(|proposal| catalog.prepare_tool(proposal, question, &preferences, requested_on))
            .transpose()?,
    };
    state.pending_abstract_review = false;
    state.pending_delivery = false;
    let mut requested = saved_origin.as_ref().map_or_else(
        || coverage::from_question(question, survey),
        |origin| {
            if resume_saved_evidence {
                state
                    .outstanding
                    .unwrap_or_else(|| coverage::from_question(&origin.question, origin.survey))
            } else {
                continuation::coverage(
                    origin,
                    state.collected.evidence.len(),
                    state.outstanding,
                    question,
                )
            }
        },
    );
    let mut skipped_secondary = None;
    // A validated refinement has its own deterministic coverage report. The
    // model may have interpreted the request, which is not a synthesis step.
    let refining_datasets = dataset_plan.is_some();
    let dataset_request = match dataset_plan {
        Some(plan) => Some(plan),
        None => datasets::Plan::new(catalog, question, call.as_ref(), requested)?,
    };
    let secondary_index = if resuming || required.is_some() || dataset_request.is_some() {
        None
    } else {
        pair.map(|[_, secondary]| secondary.to_owned())
            .or(secondary_index)
            .or_else(|| {
                if run.max_search_pages == Some(1) {
                    return None;
                }
                comparison::default_survey_index(call.as_ref()?, question, requested, &preferences)
            })
    };
    if let Some(index) = secondary_index.as_ref() {
        let years = call
            .as_ref()
            .map_or_else(PublicationYears::default, Call::publication_years);
        let unsupported = years
            .is_restricted()
            .then(|| sources::find(&index))
            .flatten()
            .filter(|source| !sources::supports_publication_years(source));
        if comparison::is_paper_index(&index) && !preferences.enabled(&index) {
            skipped_secondary = Some(format!(
                "{} 已关闭，已跳过该补充来源。",
                comparison::index_label(&index)
            ));
        } else if let Some(source) = unsupported {
            skipped_secondary = Some(format!(
                "{} 无法限定{}，已跳过该补充来源。",
                source.title,
                years.label()
            ));
        } else {
            state.progress.comparison = Some(comparison::IndexComparison::new(
                index.clone(),
                call.as_ref(),
                &preferences,
            )?);
        }
    }
    let skill = saved_origin.as_ref().map_or(skill, |origin| {
        origin.skill.clone().filter(|name| {
            (preferences.enabled(name) && catalog.builtin.iter().any(|s| s.name == name))
                || catalog.installed.iter().any(|s| s.name == *name)
                || catalog
                    .project
                    .iter()
                    .any(|s| name.strip_prefix("project:") == Some(s.name.as_str()))
        })
    });
    let new_origin = if resuming {
        None
    } else {
        call.as_ref()
            .and_then(|call| Origin::from_call(call, question, skill.clone(), survey, requested_on))
    };
    let origin = saved_origin.as_ref().or(new_origin.as_ref());
    if !resuming {
        state.progress.subquestions = call.as_ref().and_then(|call| {
            subquestions::Plan::new(
                question,
                call,
                &subquestions,
                state.progress.comparison.is_some(),
            )
        });
    }
    let allows_openalex_citations = coverage::allows_openalex_citations(
        origin.map_or(question, |origin| origin.question.as_str()),
    );
    let research_question = if let Some(prior) = &saved_origin {
        let instruction = if resume_saved_evidence {
            "请用已收录文献的核对结果整理答复。"
        } else {
            "请结合本次新增和此前收录的可见资料整理答复。"
        };
        format!(
            "原调研问题：{}\n本轮开始前已收录 {} 条来源。用户本次要求：{}。{instruction}",
            prior.question,
            state.collected.evidence.len(),
            question
        )
    } else {
        question.to_owned()
    };
    if !resuming {
        let pageable = match &call {
            Some(Call::PubmedSearch(..)) => true,
            Some(Call::Source(source, ..)) => sources::supports_paging(source),
            _ => false,
        };
        if !pageable && requested == coverage::Coverage::survey() {
            requested = coverage::Coverage::default();
        }
    }
    let evidence_depth = synthesis_evidence::Depth::for_request(
        question,
        saved_origin
            .as_ref()
            .map(|origin| (origin.question.as_str(), origin.survey)),
        requested,
    );
    let mut checks = SynthesisChecks::default();
    if !resuming
        && dataset_request.is_none()
        && run.iterations >= run.max_iterations
        && evidence_depth != synthesis_evidence::Depth::Bibliography
    {
        return Err("本次模型轮数已用完，无法在检索后整理答复。".into());
    }
    if let Some(call) = call.as_mut().filter(|_| primary_enabled) {
        evidence_depth.prepare(call);
    }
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
                .load_skill(
                    &name,
                    agent.console.project,
                    &preferences,
                    call.is_some(),
                    agent.store,
                )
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
    let fetched = &mut state.collected;
    let prior_source_count = resuming.then_some(fetched.evidence.len());
    if resuming {
        fetched.publish_searches(None);
    }
    if resume_saved_evidence {
        let collected = fetched.evidence.len();
        fetched.note = (collected < requested.min_sources).then(|| {
            format!(
                "原请求至少需要 {} 篇，已收录 {collected} 篇。",
                requested.min_sources
            )
        });
        if let Some(activity) = &mut fetched.research_tool {
            // Older checkpoints copied the interrupted delivery's status.
            if activity.status == ResearchToolStatus::Stopped {
                activity.status = if state.progress.primary_page_error.is_some()
                    || activity
                        .database_searches
                        .iter()
                        .any(|s| s.status == SearchStatus::Failed)
                {
                    ResearchToolStatus::Failed
                } else if collected == 0 {
                    ResearchToolStatus::NoResults
                } else {
                    ResearchToolStatus::Succeeded
                };
            }
            activity.synthesis_sources = None;
            activity.can_continue = false;
            activity.continuation_project = None;
        }
    }
    if let Some(limit) = run.max_context_sources {
        fetched.kept_sources.truncate(limit as usize);
    }
    let mut visible = Vec::new();
    let flag = running.allow_stop();
    let writes = crate::storage::chat::ReviewWrites::new(revision);
    let pages = checkpoint::PageCheckpoint {
        store: agent.store,
        writes: &writes,
        chat: &chat,
        id,
        binding: &binding,
        project: agent.console.project,
        question,
        origin,
        skipped_secondary: secondary_index.as_deref().zip(skipped_secondary.as_deref()),
        requested,
    };
    let work = async {
        if let Some(plan) = dataset_request {
            let lookup_only = refining_datasets
                || run.iterations == 0
                || evidence_depth == synthesis_evidence::Depth::Bibliography;
            let mut summary = plan
                .collect(agent, model, &mut run, fetched, &mut state.search)
                .await?;
            if refining_datasets {
                if let Some(source) = datasets::repository_change(question) {
                    summary.insert_str(0, &format!("按原检索方向在 {} 重新检索。本轮独立编号，检索结果是新候选，尚未核实与原数据集的对应关系。\n\n", source.title));
                }
            }
            if lookup_only || fetched.evidence.is_empty() {
                return Ok(Delivery::Datasets(summary));
            }
            fetched.append_note(&summary);
        } else if let Some(call) = call.as_mut().filter(|_| !resume_saved_evidence) {
            let result = fetched
                .collect(
                    agent,
                    call,
                    &research_question,
                    allows_openalex_citations,
                    survey,
                    model,
                    &mut run,
                    requested,
                    primary_enabled,
                    evidence_depth,
                    &mut state.progress,
                    &mut state.search,
                    &pages,
                )
                .await;
            fetched.publish_searches(None);
            result?;
        }
        if matches!(call, Some(Call::PubmedSearch(..) | Call::Source(..)))
            && !fetched.evidence.is_empty()
        {
            checks.progress = Some(RetrievalProgress {
                previous: prior_source_count.unwrap_or(0),
                total: fetched.evidence.len(),
            });
        }
        if let Some(skipped) = &skipped_secondary {
            fetched.append_note(skipped);
        }
        if fetched.evidence.is_empty() {
            if let Some(error) = fetched.note.take() {
                return Err(error);
            }
        }
        if evidence_depth == synthesis_evidence::Depth::Bibliography {
            return Ok(Delivery::Bibliography);
        }
        let instructions = skill.as_ref().map(|(_, text)| text.as_str());
        let limit = run.max_context_sources;
        let fresh_abstract = prior_source_count.and_then(|previous| {
            evidence_depth.select_new_cached_abstracts(
                call.as_ref(),
                fetched,
                &mut state.search,
                previous,
                limit,
            )
        });
        let primary_index = call
            .as_ref()
            .and_then(Call::topic_database)
            .map(|(id, _)| id.to_owned());
        let search_terms = match call.as_ref() {
            Some(Call::PubmedSearch(pages, _)) => Some(pages.query().terms()),
            Some(Call::Source(_, query, _)) => Some(
                state
                    .progress
                    .primary
                    .source_terms
                    .as_deref()
                    .unwrap_or(query),
            ),
            _ => None,
        }
        .map(str::to_owned);
        let make_window = |records: &Retrieved, readable: Option<usize>| {
            let ranked = relevance::ordered(
                &records.evidence,
                &research_question,
                search_terms.as_deref(),
            );
            let mut picks = records.kept_sources.clone();
            if let Some(id) = readable {
                picks.retain(|&other| other != id);
                picks.insert(0, id);
            }
            if let Some(plan) = &state.progress.subquestions {
                plan.prioritize(&mut picks, &records.evidence, &ranked, limit);
            } else if let Some(comparison) = &state.progress.comparison {
                picks = comparison.synthesis_priority(
                    primary_index.as_deref(),
                    &records.evidence,
                    &picks,
                    limit,
                    &ranked,
                );
            }
            let priorities =
                evidence_depth.synthesis_priorities(&records.evidence, &picks, &ranked);
            observations(
                &records.evidence,
                limit,
                &research_question,
                instructions,
                ObservationWindow::Synthesis(&priorities),
                records.relations(),
            )
        };
        let mut window = make_window(fetched, fresh_abstract);
        let mut saved_pubmed = None;
        if let Some(plan) = state.progress.subquestions.as_ref() {
            if preferences.enabled("pubmed")
                && matches!(evidence_depth, synthesis_evidence::Depth::Findings(_))
            {
                saved_pubmed = plan.abstract_call()?;
            }
        } else if evidence_depth.minimum_abstracts().is_some()
            && !matches!(call, Some(Call::PubmedSearch(..)))
        {
            if let Some(comparison) = state.progress.comparison.as_ref() {
                match comparison.pubmed_abstract_call() {
                    Ok(secondary) => saved_pubmed = secondary,
                    Err(error) => fetched.append_note(&error),
                }
            }
        }
        let mut abstract_call = saved_pubmed.as_mut().or(call.as_mut());
        if let Some(call) = abstract_call.as_deref_mut() {
            if evidence_depth
                .enrich(
                    agent,
                    call,
                    &mut run,
                    fetched,
                    &mut state.search,
                    &window,
                    &state.progress,
                    &pages,
                    &mut interrupted_step,
                )
                .await?
            {
                window = make_window(fetched, fresh_abstract);
            }
        }
        interrupted_step = None;
        if !resuming && !synthesis_evidence::has_content(&window) {
            // A narrow window can contain only titles even though this search
            // already returned an abstract with a paper outside the window.
            if let Some(id) = evidence_depth.select_new_cached_abstracts(
                abstract_call.as_deref(),
                fetched,
                &mut state.search,
                0,
                limit,
            ) {
                window = make_window(fetched, Some(id));
            }
        }
        if let Some(message) = evidence_depth.findings_limit(&window, !fetched.evidence.is_empty())
        {
            if !state.progress.can_continue()
                && evidence_depth.can_retry_abstract_review(
                    abstract_call.as_deref(),
                    fetched,
                    &state.search,
                    limit,
                )
            {
                state.pending_abstract_review = true;
                let continuation_note = match (limit, evidence_depth.minimum_abstracts()) {
                    (Some(limit), Some(minimum)) if (limit as usize) < minimum => {
                        format!("将模型每轮可见来源数的上限提高到至少 {minimum} 条后，可以继续核对已收录文献的摘要。")
                    }
                    _ => "可以继续核对已收录文献的摘要。".into(),
                };
                fetched.append_note(&continuation_note);
            }
            if matches!(
                run.stop_reason,
                StopReason::Completed | StopReason::EvidenceExhausted
            ) {
                run.stop_reason = if fetched.evidence.is_empty() {
                    StopReason::EvidenceExhausted
                } else {
                    StopReason::InsufficientEvidence
                };
            }
            return Err(message);
        }
        // Preserve the same next step on a returned error or Stop as on a process restart.
        state.pending_delivery = !fetched.evidence.is_empty()
            && pages.delivery_is_next(
                fetched.evidence.len(),
                &state.progress,
                checkpoint::Stage::Synthesis,
            );
        if run.iterations >= run.max_iterations {
            if run.stop_reason == StopReason::Completed {
                run.stop_reason = StopReason::IterationLimit;
            }
            return Err("已用完本次模型轮数，以下保留实际取得的资料。".into());
        }
        if window.is_empty() && !fetched.evidence.is_empty() {
            return Err("本轮模型上下文无法容纳已保存的来源，暂时无法生成带引用的答复。".into());
        }
        visible = window
            .iter()
            .map(SynthesisSource::deserialize)
            .collect::<Result<_, _>>()
            .map_err(|_| "整理答复的来源记录缺少必要字段。")?;
        let mut context = json!({"observations":window, "source_count":fetched.evidence.len(),
            "skill_instructions":instructions});
        if let Some(progress) = checks.progress {
            context["retrieval_progress"] = progress.fields();
        }
        checks.require_readable_citation =
            matches!(evidence_depth, synthesis_evidence::Depth::Findings(_))
                || (evidence_depth == synthesis_evidence::Depth::Cached
                    && visible
                        .iter()
                        .any(|source| matches!(source.level.as_str(), "摘要" | "全文节选")));
        if checks.require_readable_citation {
            context["require_readable_citation"] = true.into();
        }
        if let Some(minimum) = evidence_depth.minimum_abstracts() {
            context["minimum_abstracts"] = json!(minimum);
        }
        if let Some(call) = call.as_ref() {
            let years = call.publication_years();
            if years.is_restricted() {
                context["publication_years"] = json!(years);
            }
        }
        if let Some(note) = &fetched.note {
            context["retrieval_note"] = json!(note);
        }
        if let Some(plan) = &state.progress.subquestions {
            context["subquestions"] = plan.context(&window);
        } else if let Some(comparison) = &state.progress.comparison {
            context["index_comparison"] = comparison.model_context(&window);
        }
        pages
            .save(
                fetched,
                &state.progress,
                &state.search,
                &run,
                checkpoint::Stage::Synthesis,
            )
            .await?;
        synthesize(
            agent,
            &research_question,
            context,
            model,
            &mut run,
            &visible,
            checks,
        )
        .await
    };
    let result = crate::agent::research_stop::until_stopped(flag, work).await;
    let stopped = running.finish_stop();
    let answer = match result {
        Some(answer) if !stopped => answer,
        _ => {
            run.stop_reason = StopReason::UserStopped;
            fetched.note = None;
            if fetched.research_tool.is_none() {
                fetched.research_tool = call.as_ref().map(|call| ResearchToolActivity {
                    database_searches: Vec::new(),
                    source_providers: Vec::new(),
                    pubmed_bibliography: None,
                    pubmed_read: None,
                    dataset_search: None,
                    label: call.label().into(),
                    status: ResearchToolStatus::Stopped,
                    source_relations: Vec::new(),
                    synthesis_sources: None,
                    source_evidence: None,
                    can_continue: false,
                    continuation_project: None,
                });
            }
            let mut message = if fetched.evidence.is_empty() {
                "已停止本次调研。".into()
            } else {
                format!(
                    "已停止本次调研，保留已取得的 {} 条来源。",
                    fetched.evidence.len()
                )
            };
            if let Some(intent) = interrupted_step {
                state.pending_abstract_review = intent == ContinuationIntent::ReviewAbstracts;
                state.pending_delivery =
                    intent == ContinuationIntent::Synthesize || state.progress.can_continue();
                message.push_str(intent.instruction());
            }
            Err(message)
        }
    };
    let paper = if matches!(call, Some(Call::PubmedAbstract(_))) {
        fetched.evidence.first().and_then(|row| {
            row.text
                .as_ref()
                .map(|text| format!("{}\n{}\n\n{text}", row.title, row.locator))
        })
    } else {
        None
    };
    if answer.is_ok() {
        state.pending_delivery = false;
    }
    if let Some(tool) = &mut fetched.research_tool {
        if let (Some(index), Some(reason)) = (&secondary_index, skipped_secondary) {
            tool.search(index, comparison::index_label(index), SearchKind::Topic)
                .stop(SearchStatus::Skipped, &reason);
        }
        for search in &mut tool.database_searches {
            if search.status == SearchStatus::Planned {
                let reason = match run.stop_reason {
                    StopReason::UserStopped => "调研已停止，尚未取得本次查询回执。",
                    StopReason::SearchPageLimit => "已达到本次检索页数上限。",
                    _ => "本次调研结束前未取得该查询的结果。",
                };
                search.stop(SearchStatus::Skipped, reason);
            }
        }
    }
    state.outstanding = (state.pending_delivery
        || state.collected.evidence.len() < requested.min_sources
        || state.progress.failed_secondary_first_page()
        || (state.progress.subquestions.is_some() && state.progress.needs_topic_check()))
    .then_some(requested);
    let checkpoint = origin
        .filter(|_| state.progress.has_started())
        .map(|origin| {
            if state.progress.can_continue()
                || state.pending_abstract_review
                || state.pending_delivery
            {
                if let Some(tool) = state.collected.research_tool.as_mut() {
                    tool.can_continue = true;
                    tool.continuation_project = agent.console.project.map(str::to_owned);
                }
                json!({"status":"ready", "origin":origin, "state":state})
            } else {
                let source = if state.progress.primary_page_error.is_none() {
                    call.as_ref().map(Call::label)
                } else if state.collected.evidence.is_empty() {
                    return json!({"status":"unavailable"});
                } else {
                    state
                        .progress
                        .comparison
                        .as_ref()
                        .map(comparison::IndexComparison::label)
                };
                json!({"status":"exhausted","source":source})
            }
        });
    state
        .collected
        .prepare_bibliography(&state.search, agent.console.project);
    capture_source_evidence(&mut state.collected, agent.console.project);
    if let Some(plan) = &state.progress.subquestions {
        plan.record(&mut state.collected, agent.console.project);
    }
    let excerpts = followup::excerpts(&state.collected.evidence);
    let batch = agent
        .console
        .project
        .map(|project| crate::storage::passages::Batch {
            project: project.to_owned(),
            session: agent.session_id,
            origin: id.to_owned(),
            items: followup::materials(&state.collected),
        });
    let turn = chat.record_paper_reading(
        id,
        binding,
        question,
        outcome(run, answer, state.collected, skill_label, visible, checks),
    );
    if excerpts.as_array().is_some_and(|rows| !rows.is_empty()) {
        chat.remember_literature_excerpts(agent.console.project, id, excerpts);
    }
    if let Some(checkpoint) = checkpoint {
        chat.remember_literature_cursor(agent.console.project, id, checkpoint);
    }
    if let Some(paper) = paper {
        chat.remember_pubmed_paper_source(agent.console.project, paper);
    }
    writes
        .save_with_passages(agent.store, chat, true, batch)
        .await?;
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
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: Vec::new(),
            providers: vec!["pubmed".into()],
            pmid: Some("33241247".into()),
            locator: "PMID 33241247".into(),
            level: "题录".into(),
            title: "Graph benchmarks".into(),
            text: None,
            urls: vec!["https://pubmed.ncbi.nlm.nih.gov/33241247/".into()],
        };
        let run = AgentRun::single_decision(AgentSettings::default());
        let tool = ResearchToolActivity {
            database_searches: Vec::new(),
            source_providers: Vec::new(),
            pubmed_bibliography: None,
            pubmed_read: None,
            dataset_search: None,
            label: "PubMed MCP".into(),
            status: ResearchToolStatus::Succeeded,
            source_relations: Vec::new(),
            synthesis_sources: None,
            source_evidence: None,
            can_continue: false,
            continuation_project: None,
        };
        let visible = vec![SynthesisSource {
            id: 1,
            level: "题录".into(),
            text_truncated: false,
        }];
        let mut fetched = Retrieved {
            evidence: vec![row()],
            research_tool: Some(tool.clone()),
            ..Default::default()
        };
        capture_source_evidence(&mut fetched, Some("test-project"));
        let result = outcome(
            run,
            Ok(Delivery::Model(
                models::ResearchAnswer {
                    answer: "从题录可见该文涉及图基准 [1]。".into(),
                    claims: Value::Null,
                },
                Value::Null,
            )),
            fetched,
            Some("文献证据综述"),
            visible.clone(),
            SynthesisChecks::default(),
        );
        assert_eq!(result.run.stop_reason, StopReason::Completed);
        assert!(result
            .answer
            .contains("PMID 33241247 · https://pubmed.ncbi.nlm.nih.gov/33241247/"));
        assert_eq!(result.source_urls.len(), 1);
        assert_eq!(
            serde_json::to_value(&result.research_tool).unwrap()["source_evidence"]["sources"],
            json!([{"id":1,"title":"Graph benchmarks","level":"bibliography"}])
        );
        for invalid in ["未验证的结论 [2]。", "未验证的结论 [1] doi 10.9999/fake。"] {
            let result = outcome(
                run,
                Ok(Delivery::Model(
                    models::ResearchAnswer {
                        answer: invalid.into(),
                        claims: Value::Null,
                    },
                    Value::Null,
                )),
                Retrieved {
                    evidence: vec![row()],
                    research_tool: Some(tool.clone()),
                    note: None,
                    ..Default::default()
                },
                None,
                visible.clone(),
                SynthesisChecks::default(),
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
        let catalog = Catalog::load(None, &prefs, &store).await;
        let mut entries = Vec::new();
        catalog.publish(&mut entries, PublicationYears::default());
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry["type"] == "mcp_source")
                .count(),
            sources::all().count()
        );
        assert!(entries.iter().any(|entry| entry["name"] == "geo"));
        let query = "graph classification";
        let proposal = ResearchTool::SourceSearch {
            source: "datacite".into(),
            query: query.into(),
        };
        assert!(
            matches!(catalog.prepare_tool(&proposal, query, &prefs, local_today()), Ok(Call::Source(source, ..)) if source.id == "datacite")
        );
        let prefs = ExtensionPreferences::set(&store, "datacite", false)
            .await
            .unwrap();
        assert!(catalog
            .prepare_tool(&proposal, query, &prefs, local_today())
            .is_err());
        let unknown = ResearchTool::SourceSearch {
            source: "https://localhost/papers".into(),
            query: query.into(),
        };
        assert!(catalog
            .prepare_tool(&unknown, query, &prefs, local_today())
            .is_err());
    }
}
