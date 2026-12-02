//! Opt-in provider smoke tests for literature synthesis and continuation.
//!
//! Select a provider and model through the existing `KAGENT_CHAT_PROVIDER`
//! and `KAGENT_CHAT_MODEL` startup settings, then explicitly set
//! `KAGENT_RUN_LIVE_RESEARCH_EVAL=1` and run:
//!
//! `cargo test --offline --locked -p kagent-desktop live_public_pubmed_review -- --ignored --nocapture`
//!
//! Use the filter `live_configured_melanoma_continuation` to exercise a second
//! question after reopening the disposable store. Both tests use the normal
//! provider credential lookup, fixed public questions and no attached project.
//! They report counts, public PMIDs, and failure categories. Individual claims
//! still need comparison against the cited abstracts.

use crate::{
    agent::{dispatcher::Dispatcher, service::DesktopAgent},
    models::catalog::{default_selection, ModelProvider, ModelSelection},
    projects::ProjectStore,
    research::{pubmed, sources},
    servers::local_console::{trace::Recorder, LocalConsole, Scope},
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::{
        research_loop::{
            cites_known_sources, AgentSettings, PubmedBibliography, ResearchToolStatus, StopReason,
            SynthesisSource,
        },
        respond,
    },
    chat::{trace::StepState, Action, ChatTurn},
    monitor::FleetMonitor,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::Path,
    time::Duration,
};

const QUESTION: &str = "请只用 PubMed 检索 2013 至 2025 年发表的 8 篇有关作物授粉（crop pollination）的文献，关注野生传粉者多样性和管理蜂群的贡献。先读至少两篇相关摘要，再总结主要发现。使用「证据比较」和「研究局限」两个小节，写约 500 至 700 字，比较相同与不同的发现，并为关键结论给出行内引文。";
const MIN_PAPERS: usize = 8;
const MIN_CITED_ABSTRACTS: usize = 2;
const MIN_PROSE_CHARS: usize = 300;
const MAX_ROUNDS: u32 = 10;
const MAX_SEARCH_PAGES: u32 = 3;
const MAX_CONTEXT_SOURCES: u32 = 12;
const DEADLINE: Duration = Duration::from_secs(180);

#[derive(Debug, PartialEq, Eq)]
struct ReviewMetrics {
    papers: usize,
    cited_abstracts: usize,
    prose_chars: usize,
}

#[test]
fn review_checks_require_cited_abstracts_and_reject_unknown_citations() {
    let mut turn = synthetic_review();
    let metrics = check_review(&turn).expect("grounded synthetic review");
    assert_eq!(metrics.papers, MIN_PAPERS);
    assert_eq!(metrics.cited_abstracts, MIN_CITED_ABSTRACTS);
    assert!(metrics.prose_chars >= MIN_PROSE_CHARS);

    let mut only_titles = turn.clone();
    for source in only_titles
        .research_tool
        .as_mut()
        .unwrap()
        .synthesis_sources
        .as_mut()
        .unwrap()
    {
        source.level = "题录".into();
    }
    assert_eq!(
        check_review(&only_titles),
        Err("review did not cite enough distinct PubMed abstracts")
    );

    turn.answer = turn.answer.replacen("[2]", "[99]", 1);
    assert_eq!(
        check_review(&turn),
        Err("review contains missing or unverified inline citations")
    );
}

#[tokio::test]
async fn review_deadline_reports_timeout_instead_of_a_pass() {
    use std::future::pending;
    assert!(matches!(
        await_review(Duration::from_millis(1), pending()).await,
        Err(ReviewFailure::Deadline)
    ));
}

#[tokio::test]
async fn public_review_failures_keep_http_status_without_logging_response_text() {
    let request = async { Err("OpenAI 请求失败（HTTP 503），private response".into()) };
    let failure = await_review(DEADLINE, request).await.unwrap_err();
    assert_eq!(failure, ReviewFailure::Http(503));
    assert_eq!(
        ReviewFailure::from_message("unclassified private detail"),
        ReviewFailure::Other
    );
}

fn synthetic_review() -> ChatTurn {
    let prose = format!(
        "科研回答\n\n## 证据比较\n{} [1] [2]\n\n## 研究局限\n不同地区和作物的条件限制了证据外推。\n\n来源\n\n[1] A",
        "不同种植环境下的试验比较了野生传粉者和管理蜂群。".repeat(16)
    );
    let sources: Vec<_> = (1..=MIN_PAPERS)
        .map(|id| serde_json::json!({"id": id, "pmid": id.to_string()}))
        .collect();
    let urls: Vec<_> = (1..=MIN_PAPERS)
        .map(|id| format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"))
        .collect();
    serde_json::from_value(serde_json::json!({
        "action": "research",
        "mode": "model",
        "user": QUESTION,
        "answer": prose,
        "evidence": [],
        "source_urls": urls,
        "agent_run": {
            "iterations": 4, "max_iterations": MAX_ROUNDS, "tool_calls": 2,
            "max_search_pages": MAX_SEARCH_PAGES, "stop_reason": "completed",
        },
        "research_tool": {
            "label": "PubMed MCP · 查题录",
            "status": "succeeded",
            "pubmed_bibliography": {"project": null, "sources": sources},
            "synthesis_sources": [
                {"id": 1, "level": "摘要", "text_truncated": false},
                {"id": 2, "level": "摘要", "text_truncated": true},
            ],
        },
    }))
    .unwrap()
}

fn check_review(turn: &ChatTurn) -> Result<ReviewMetrics, &'static str> {
    if turn.action != Action::Research || turn.mode != "model" {
        return Err("expected a model-backed research receipt");
    }
    let run = turn.agent_run.ok_or("research run counters are missing")?;
    if run.iterations < 2
        || run.iterations > MAX_ROUNDS
        || run.max_iterations != MAX_ROUNDS
        || run.max_search_pages != Some(MAX_SEARCH_PAGES)
        || run.tool_calls == 0
        || matches!(
            run.stop_reason,
            StopReason::UserStopped
                | StopReason::ToolError
                | StopReason::ModelError
                | StopReason::LocalOnly
        )
    {
        return Err("research run did not produce a usable bounded result");
    }
    let tool = turn
        .research_tool
        .as_ref()
        .ok_or("research tool receipt is missing")?;
    if tool.status != ResearchToolStatus::Succeeded || !tool.label.starts_with("PubMed") {
        return Err("the scoped PubMed lookup did not succeed");
    }
    let bib = tool
        .pubmed_bibliography
        .as_ref()
        .filter(|bib| bib.project.is_none())
        .ok_or("isolated PubMed bibliography is missing")?;
    let pmids: BTreeSet<_> = turn
        .source_urls
        .iter()
        .filter_map(|url| pubmed::id_from_url(url))
        .collect();
    let papers = bib
        .sources
        .iter()
        .filter_map(|source| bib.pmid(source.id))
        .filter(|pmid| pmids.contains(pmid))
        .collect::<BTreeSet<_>>()
        .len();
    if papers < MIN_PAPERS {
        return Err("too few verified PubMed papers were retrieved");
    }
    let (prose, _) = turn
        .answer
        .rsplit_once("\n\n来源\n\n")
        .ok_or("review body and host bibliography were not both present")?;
    let prose_chars = prose.chars().filter(|ch| !ch.is_whitespace()).count();
    if prose_chars < MIN_PROSE_CHARS || !prose.contains("证据比较") || !prose.contains("局限")
    {
        return Err("review is too short or omitted evidence comparison or limitations");
    }
    let visible = tool
        .synthesis_sources
        .as_deref()
        .ok_or("no accepted synthesis with visible evidence")?;
    let cited_abstracts = cited_abstract_ids(prose, visible, bib, &pmids)?.len();
    if cited_abstracts < MIN_CITED_ABSTRACTS {
        return Err("review did not cite enough distinct PubMed abstracts");
    }
    Ok(ReviewMetrics {
        papers,
        cited_abstracts,
        prose_chars,
    })
}

fn cited_abstract_ids(
    prose: &str,
    visible: &[SynthesisSource],
    bib: &PubmedBibliography,
    pmids: &BTreeSet<&str>,
) -> Result<BTreeSet<usize>, &'static str> {
    let cited_abstracts = std::cell::RefCell::new(BTreeSet::new());
    if !cites_known_sources(prose, |id| {
        let Some(source) = visible.iter().find(|source| source.id == id) else {
            return false;
        };
        if !bib.pmid(id).is_some_and(|pmid| pmids.contains(pmid)) {
            return false;
        }
        if source.level == "摘要" {
            cited_abstracts.borrow_mut().insert(id);
        }
        true
    }) {
        return Err("review contains missing or unverified inline citations");
    }
    Ok(cited_abstracts.into_inner())
}

#[derive(Debug, PartialEq, Eq)]
enum ReviewFailure {
    Deadline,
    Http(u16),
    ModelConnection,
    ModelResponse,
    QueryRejected,
    Other,
}

impl ReviewFailure {
    // The desktop returns a localized message across its IPC boundary. Report only
    // its status or category, never response bodies, paths or credential values.
    fn from_message(message: &str) -> Self {
        if let Some(status) = message
            .split_once("（HTTP ")
            .and_then(|(_, tail)| tail.split_once('）'))
            .and_then(|(code, _)| code.parse::<u16>().ok())
            .filter(|code| (100..=599).contains(code))
        {
            return Self::Http(status);
        }
        if message.starts_with("模型连接失败") || message.starts_with("模型请求超时") {
            return Self::ModelConnection;
        }
        if [
            "模型返回了无效",
            "模型响应",
            "模型未按约定",
            "模型提案",
            "模型未返回",
        ]
        .iter()
        .any(|prefix| message.starts_with(prefix))
        {
            return Self::ModelResponse;
        }
        if message.starts_with("自动检索") {
            return Self::QueryRejected;
        }
        Self::Other
    }
}

async fn await_review(
    deadline: Duration,
    request: impl Future<Output = Result<ChatTurn, String>>,
) -> Result<ChatTurn, ReviewFailure> {
    tokio::time::timeout(deadline, request)
        .await
        .map_err(|_| ReviewFailure::Deadline)?
        .map_err(|error| ReviewFailure::from_message(&error))
}

async fn configured_review() -> (tempfile::TempDir, ModelSelection) {
    assert!(
        std::env::var("KAGENT_RUN_LIVE_RESEARCH_EVAL").is_ok_and(|value| value == "1"),
        "set KAGENT_RUN_LIVE_RESEARCH_EVAL=1 to authorize the public live review"
    );
    assert!(
        ["KAGENT_CHAT_PROVIDER", "KAGENT_CHAT_MODEL"]
            .iter()
            .all(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty())),
        "select both KAGENT_CHAT_PROVIDER and KAGENT_CHAT_MODEL for the isolated live review"
    );
    let model = default_selection()
        .unwrap_or_else(|_| panic!("the configured live review provider or model is unavailable"));
    assert!(
        model.provider != ModelProvider::Local,
        "the live review requires a model endpoint"
    );

    let directory = tempfile::tempdir().expect("create isolated review directory");
    let store = ChatStore::new(directory.path().into());
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: MAX_ROUNDS,
                max_search_pages: Some(MAX_SEARCH_PAGES),
                max_context_sources: Some(MAX_CONTEXT_SOURCES),
            },
        )
        .await
        .expect("configure review budgets");
    let disabled: BTreeMap<_, _> = sources::all().map(|source| (source.id, false)).collect();
    store
        .write_research_setting("extensions", disabled)
        .await
        .expect("scope the review to PubMed");
    (directory, model)
}

async fn review_turn(
    directory: &Path,
    model: &ModelSelection,
    question: &str,
    id: &str,
) -> ChatTurn {
    let store = ChatStore::new(directory.into());
    let projects = ProjectStore::new(directory.into());
    let fleet = FleetMonitor::new();
    let routes = Dispatcher::default();
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &projects,
        session_id: None,
        fleet: &fleet,
        routes: &routes,
        model_selection: Some(model),
        console: Scope {
            console: &console,
            project: None,
        },
    };
    let recorder = Recorder::new(console.clone(), None, |_| {});
    let turn = await_review(DEADLINE, recorder.run(respond(&agent, question, Some(id))))
        .await
        .expect("run public live review");
    if let Some(run) = turn.agent_run.filter(|run| {
        matches!(
            run.stop_reason,
            StopReason::ToolError | StopReason::ModelError
        )
    }) {
        let failed_step = turn
            .execution_trace
            .as_ref()
            .and_then(|trace| {
                trace
                    .steps
                    .iter()
                    .rev()
                    .find(|step| step.state == StepState::Failed)
            })
            .map(|step| (step.source, ReviewFailure::from_message(&step.output)));
        eprintln!(
            "review stopped: {:?}, {} rounds, {} tool calls, last failed step: {failed_step:?}",
            run.stop_reason, run.iterations, run.tool_calls
        );
    }
    turn
}

#[tokio::test]
#[ignore = "requires explicit opt-in, a configured real model and the public PubMed MCP service"]
async fn live_public_pubmed_review() {
    let (directory, model) = configured_review().await;
    let turn = review_turn(
        directory.path(),
        &model,
        QUESTION,
        "00000000-0000-4000-8000-000000000701",
    )
    .await;
    let metrics = check_review(&turn).expect("validate public live review");
    let run = turn.agent_run.unwrap();
    eprintln!(
        "public review: {} papers, {} cited abstracts, {} prose characters, {} rounds, {} tool calls",
        metrics.papers, metrics.cited_abstracts, metrics.prose_chars, run.iterations, run.tool_calls
    );
}

fn synthetic_melanoma() -> ChatTurn {
    let mut turn = synthetic_review();
    turn.answer = "黑色素瘤进展 [1][2]。\n\n来源\n\n[1] Melanoma outcomes\nPMID 1\n\n[2] Melanoma treatment\nPMID 2".into();
    turn
}

#[test]
fn melanoma_check_accepts_doi_links_and_rejects_ambiguous_pmids() {
    let mut turn = synthetic_melanoma();
    turn.source_urls
        .push("https://doi.org/10.1234/example".into());
    assert!(melanoma_page(&turn, &[]).is_ok());
    let mut repeated_url = turn.clone();
    repeated_url
        .source_urls
        .push("https://pubmed.ncbi.nlm.nih.gov/1".into());
    assert!(melanoma_page(&repeated_url, &[]).is_err());
    let paper = &mut turn
        .research_tool
        .as_mut()
        .unwrap()
        .pubmed_bibliography
        .as_mut()
        .unwrap()
        .sources[1];
    paper.pmid = "1".into();
    assert!(melanoma_page(&turn, &[]).is_err());
}

#[test]
fn melanoma_check_requires_a_new_cited_on_topic_abstract() {
    let mut turn = synthetic_melanoma();
    assert_eq!(melanoma_page(&turn, &["1"]).unwrap().1, vec!["2"]);

    turn.answer = turn
        .answer
        .replace("Melanoma treatment", "Colon cancer treatment");
    assert!(melanoma_page(&turn, &["1"]).is_err());
    turn.answer = turn
        .answer
        .replace("Colon cancer treatment", "Melanoma treatment");
    turn.research_tool
        .as_mut()
        .unwrap()
        .synthesis_sources
        .as_mut()
        .unwrap()[1]
        .level = "题录".into();
    assert!(melanoma_page(&turn, &["1"]).is_err());
}

fn melanoma_page<'a>(
    turn: &'a ChatTurn,
    previous: &[&str],
) -> Result<(Vec<&'a str>, Vec<&'a str>), &'static str> {
    let tool = turn
        .research_tool
        .as_ref()
        .ok_or("missing research receipt")?;
    if turn.action != Action::Research
        || turn.mode != "model"
        || tool.status != ResearchToolStatus::Succeeded
    {
        return Err("expected a successful model-backed research turn");
    }
    let bib = tool
        .pubmed_bibliography
        .as_ref()
        .ok_or("missing PubMed bibliography")?;
    let mut links = BTreeSet::new();
    for pmid in turn
        .source_urls
        .iter()
        .filter_map(|url| pubmed::id_from_url(url))
    {
        if !links.insert(pmid) {
            return Err("source links repeat a PubMed paper");
        }
    }
    let pmids: Vec<_> = (1..=bib.sources.len())
        .map(|id| bib.pmid(id).filter(|pmid| links.contains(pmid)))
        .collect::<Option<_>>()
        .ok_or("PMIDs are ambiguous or missing from the source links")?;
    if links.len() != pmids.len() || !pmids.starts_with(previous) || pmids.len() <= previous.len() {
        return Err("expected stable source numbering and new distinct PubMed papers");
    }
    let (prose, references) = turn
        .answer
        .rsplit_once("\n\n来源\n\n")
        .ok_or("missing host bibliography")?;
    let visible = tool
        .synthesis_sources
        .as_deref()
        .ok_or("missing accepted synthesis")?;
    let cited = cited_abstract_ids(prose, visible, bib, &links)?;
    let mut new_topic_abstracts = Vec::new();
    for id in cited.into_iter().filter(|id| *id > previous.len()) {
        let prefix = format!("[{id}] ");
        if references
            .split("\n\n")
            .filter_map(|entry| entry.lines().next())
            .filter_map(|line| line.strip_prefix(&prefix))
            .any(|title| {
                title.to_ascii_lowercase().contains("melanoma") || title.contains("黑色素瘤")
            })
        {
            new_topic_abstracts.push(pmids[id - 1]);
        }
    }
    if new_topic_abstracts.is_empty() {
        return Err("no newly retrieved melanoma paper with a model-observed abstract was cited");
    }
    Ok((pmids, new_topic_abstracts))
}

#[tokio::test]
#[ignore = "requires explicit opt-in, a configured real model and the public PubMed MCP service"]
async fn live_configured_melanoma_continuation() {
    let (directory, model) = configured_review().await;
    let first = review_turn(
        directory.path(),
        &model,
        "继续调研黑色素瘤的文献",
        "00000000-0000-4000-8000-000000000702",
    )
    .await;
    assert!(
        first
            .research_tool
            .as_ref()
            .is_some_and(|tool| tool.can_continue),
        "first search has no continuation"
    );
    let resumed = review_turn(
        directory.path(),
        &model,
        "继续检索",
        "00000000-0000-4000-8000-000000000703",
    )
    .await;
    let (first_pmids, first_cited) = melanoma_page(&first, &[]).expect("first melanoma search");
    let (pmids, next_cited) =
        melanoma_page(&resumed, &first_pmids).expect("resumed melanoma search");
    eprintln!("melanoma review: {} -> {} distinct papers, new cited on-topic abstracts in each turn: {first_cited:?} -> {next_cited:?}", first_pmids.len(), pmids.len());
}
