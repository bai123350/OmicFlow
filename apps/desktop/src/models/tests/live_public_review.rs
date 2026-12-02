//! Opt-in provider smoke test for a longer literature synthesis.
//!
//! Select a provider and model through the existing `KAGENT_CHAT_PROVIDER`
//! and `KAGENT_CHAT_MODEL` startup settings, then explicitly set
//! `KAGENT_RUN_LIVE_RESEARCH_EVAL=1` and run:
//!
//! `cargo test --offline --locked -p kagent-desktop live_public_pubmed_review -- --ignored --nocapture`
//!
//! Normal provider credential lookup still applies. The test uses a fixed
//! public question, a disposable store, and no project or remote hosts. It
//! prints counts only. It checks structure and citation provenance. Assessing
//! whether individual claims follow from the cited abstracts needs review.

use crate::{
    agent::{dispatcher::Dispatcher, service::DesktopAgent},
    models::catalog::{default_selection, ModelProvider},
    projects::ProjectStore,
    research::{pubmed, sources},
    servers::local_console::{trace::Recorder, LocalConsole, Scope},
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::{
        research_loop::{cites_known_sources, AgentSettings, ResearchToolStatus, StopReason},
        respond,
    },
    chat::{Action, ChatTurn},
    monitor::FleetMonitor,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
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
        Err("public review exceeded its deadline")
    ));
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
    let cited_abstracts = cited_abstracts.into_inner().len();
    if cited_abstracts < MIN_CITED_ABSTRACTS {
        return Err("review did not cite enough distinct PubMed abstracts");
    }
    Ok(ReviewMetrics {
        papers,
        cited_abstracts,
        prose_chars,
    })
}

async fn await_review(
    deadline: Duration,
    request: impl Future<Output = Result<ChatTurn, String>>,
) -> Result<ChatTurn, &'static str> {
    tokio::time::timeout(deadline, request)
        .await
        .map_err(|_| "public review exceeded its deadline")?
        .map_err(|_| "public review request failed")
}

#[tokio::test]
#[ignore = "requires explicit opt-in, a configured real model and the public PubMed MCP service"]
async fn live_public_pubmed_review() {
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
    let projects = ProjectStore::new(directory.path().into());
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
        model_selection: Some(&model),
        console: Scope {
            console: &console,
            project: None,
        },
    };
    let recorder = Recorder::new(console.clone(), None, |_| {});
    let turn = await_review(
        DEADLINE,
        recorder.run(respond(
            &agent,
            QUESTION,
            Some("00000000-0000-4000-8000-000000000701"),
        )),
    )
    .await
    .expect("run public live review");
    let metrics = check_review(&turn).expect("validate public live review");
    let run = turn.agent_run.unwrap();
    eprintln!(
        "public review: {} papers, {} cited abstracts, {} prose characters, {} rounds, {} tool calls",
        metrics.papers, metrics.cited_abstracts, metrics.prose_chars, run.iterations, run.tool_calls
    );
}
