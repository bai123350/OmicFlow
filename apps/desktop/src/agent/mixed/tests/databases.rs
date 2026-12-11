use super::*;
use crate::{
    agent::service::DesktopAgent, projects::ProjectStore,
    research::extensions::ExtensionPreferences,
};
use kagent_core::agent::{intervention::ControlAction, research_loop::SearchStatus, respond};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::Mutex,
};

const ID: &str = "00000000-0000-4000-8000-000000000041";
const PAUSE: &str = "00000000-0000-4000-8000-000000000042";
const RESUME: &str = "00000000-0000-4000-8000-000000000043";

struct FixtureIo {
    crossref: String,
    calls: Mutex<Vec<Database>>,
}

impl ResearchIo for FixtureIo {
    async fn bibliography(
        &self,
        work: &MixedWork,
        store: &ChatStore,
        db: Database,
    ) -> Result<Vec<Record>, String> {
        self.calls.lock().unwrap().push(db);
        let fetch = research::plan_bibliography(work, store, db);
        match db {
            Database::Crossref => {
                let page = research::CROSSREF_ENDPOINT.scope(self.crossref.clone(),fetch).await?;
                store.intervene(ID.into(),Some(0),ControlAction::Pause,String::new(),PAUSE.into()).await.unwrap();
                Ok(page)
            }
            Database::OpenAlex => {
                research::sources::SEARCH_PAGE_FIXTURE.scope(|source, args| {
                    assert_eq!(source,"openalex");
                    assert_eq!(args["query"],"graph learning");
                    assert_eq!(args["publication_years"],serde_json::json!({"from":2021,"to":2024}));
                    serde_json::json!({"records":[
                        {"id":"W1","title":"Same paper in OpenAlex","detail":null,"url":"https://openalex.org/W1","identity_urls":["https://doi.org/10.1234/graphs"]},
                        {"id":"W2","title":"Distinct paper","detail":null,"url":"https://openalex.org/W2"}],
                        "total":2,"has_more":false})
                },fetch).await
            }
            _ => panic!("unexpected database {}", db.label()),
        }
    }
    async fn preflight(&self, _: &MixedWork) -> Result<Binding, String> {
        Err("offline".into())
    }
}

async fn search_then_resume(disable_second: bool) {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/helper.py".into()));
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &ProjectStore::new(dir.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: None,
        console: Scope {
            console: &LocalConsole::default(),
            project: Some("project"),
        },
    };
    let question =
        "科研计划：比较2021年至2024年的研究；文献：graph learning；数据库：Crossref、OpenAlex；node-a /lab";
    let registered = respond(&agent, question, Some(ID)).await.unwrap();
    assert!(registered.answer.contains("Crossref、OpenAlex"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let io = Arc::new(FixtureIo {
        crossref: format!("http://{}/works", listener.local_addr().unwrap()),
        calls: Default::default(),
    });
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut head).unwrap() > 0);
        }
        assert!(head.contains("query.bibliographic=graph+learning"));
        assert!(
            head.contains("from-pub-date%3A2021-01-01")
                && head.contains("until-pub-date%3A2024-12-31")
        );
        let body = r#"{"status":"ok","message-type":"work-list","message":{"items":[{"title":["Graph paper"],"DOI":"10.1234/graphs"}],"total-results":1}}"#;
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    tick(&store, &io).await.unwrap();
    server.join().unwrap();
    assert_eq!(*io.calls.lock().unwrap(), [Database::Crossref]);
    let reopened = ChatStore::new(dir.path().into());
    let paused = reopened.mixed_plan(ID.into()).await.unwrap().unwrap();
    let receipt = paused.steps[0].bibliography.as_ref().unwrap();
    assert_eq!(receipt.next(), Some(Database::OpenAlex));
    assert_eq!(receipt.database_searches[0].added, 1);
    if disable_second {
        ExtensionPreferences::set(&reopened, "openalex", false)
            .await
            .unwrap();
    }
    reopened
        .intervene(
            ID.into(),
            Some(1),
            ControlAction::Resume,
            String::new(),
            RESUME.into(),
        )
        .await
        .unwrap();
    tick(&reopened, &io).await.unwrap();
    tick(&reopened, &io).await.unwrap();
    assert_eq!(
        *io.calls.lock().unwrap(),
        [Database::Crossref, Database::OpenAlex]
    );
    let final_plan = reopened.mixed_plan(ID.into()).await.unwrap().unwrap();
    let step = &final_plan.steps[0];
    let receipt = step.bibliography.as_ref().unwrap();
    let report = respond(
        &DesktopAgent {
            store: &reopened,
            ..agent
        },
        "任务结果",
        None,
    )
    .await
    .unwrap();
    assert!(report.answer.contains("Crossref、OpenAlex"));
    assert!(report.source_urls.iter().any(|url| url == DOI));
    let second = &receipt.database_searches[1];
    if disable_second {
        assert_eq!(step.state, "failed");
        assert_eq!(second.status, SearchStatus::Failed);
        assert_eq!(second.pages_read, 0);
        assert!(report.answer.contains("已在 MCP 设置中关闭"));
        assert_eq!(report.source_urls.len(), 1);
        ExtensionPreferences::set(&reopened, "openalex", true)
            .await
            .unwrap();
        reopened
            .intervene(
                ID.into(),
                Some(2),
                ControlAction::Pause,
                String::new(),
                "00000000-0000-4000-8000-000000000044".into(),
            )
            .await
            .unwrap();
        reopened
            .intervene(
                ID.into(),
                Some(3),
                ControlAction::Resume,
                String::new(),
                "00000000-0000-4000-8000-000000000045".into(),
            )
            .await
            .unwrap();
        tick(&reopened, &io).await.unwrap();
        let retried = reopened.mixed_plan(ID.into()).await.unwrap().unwrap();
        assert_eq!(retried.steps[0].state, "succeeded");
        assert_eq!(
            kagent_core::agent::mixed::source_urls(&retried.steps),
            [DOI, "https://openalex.org/W2"]
        );
        assert_eq!(
            *io.calls.lock().unwrap(),
            [Database::Crossref, Database::OpenAlex, Database::OpenAlex]
        );
    } else {
        assert_eq!(step.state, "succeeded");
        assert_eq!(
            (second.returned, second.added, second.pages_read),
            (2, 1, 1)
        );
        assert_eq!(
            receipt.records[0].providers,
            [Database::Crossref, Database::OpenAlex]
        );
        assert_eq!(report.source_urls, [DOI, "https://openalex.org/W2"]);
        assert!(report
            .answer
            .contains("OpenAlex · 已读取 1 页，返回 2 条，新增 1 条"));
    }
}

#[tokio::test]
async fn plan_resumes_the_second_database_and_merges_its_observed_identifiers() {
    search_then_resume(false).await;
}

#[tokio::test]
async fn plan_reports_a_disabled_second_database_with_the_first_databases_evidence() {
    search_then_resume(true).await;
}

#[tokio::test]
async fn resuming_during_the_next_database_retries_the_previous_failure_once() {
    use crate::storage::mixed::ResearchPlanRegistration;

    struct ResumeDuringSearch(Mutex<Vec<Database>>);
    impl ResearchIo for ResumeDuringSearch {
        async fn bibliography(
            &self,
            _: &MixedWork,
            store: &ChatStore,
            db: Database,
        ) -> Result<Vec<Record>, String> {
            let attempt = {
                let mut calls = self.0.lock().unwrap();
                calls.push(db);
                calls.len()
            };
            let url = match (db, attempt) {
                (Database::Crossref, 1) => return Err("服务暂不可用".into()),
                (Database::OpenAlex, 2) => {
                    store
                        .intervene(
                            ID.into(),
                            Some(0),
                            ControlAction::Pause,
                            String::new(),
                            PAUSE.into(),
                        )
                        .await?;
                    for _ in 0..2 {
                        store
                            .intervene(
                                ID.into(),
                                Some(1),
                                ControlAction::Resume,
                                String::new(),
                                RESUME.into(),
                            )
                            .await?;
                    }
                    "https://openalex.org/W2"
                }
                (Database::Crossref, 3) => DOI,
                _ => panic!("unexpected request {attempt} for {db:?}"),
            };
            Ok(vec![Record::new(
                db.label().into(),
                String::new(),
                vec![url.into()],
            )])
        }
        async fn preflight(&self, _: &MixedWork) -> Result<Binding, String> {
            Err("offline".into())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let turn = chat.record_assignment(ID, "科研计划", "已登记".into(), &[], &BTreeMap::new());
    store
        .reserve_mixed_with_decision(
            revision,
            chat,
            turn,
            ResearchPlanRegistration {
                databases: vec![Database::Crossref, Database::OpenAlex],
                topic: "graph learning".into(),
                goal: "对比图学习指标".into(),
                project: "project".into(),
                targets: vec![("node-a".into(), "/lab".into(), "helper".into())],
                config: None,
                required_metrics: vec![],
            },
        )
        .await
        .unwrap();
    let io = Arc::new(ResumeDuringSearch(Default::default()));
    tick(&store, &io).await.unwrap();
    let reopened = ChatStore::new(dir.path().into());
    tick(&reopened, &io).await.unwrap();
    assert_eq!(
        *io.0.lock().unwrap(),
        [Database::Crossref, Database::OpenAlex, Database::Crossref]
    );
    let plan = reopened.mixed_plan(ID.into()).await.unwrap().unwrap();
    let step = &plan.steps[0];
    assert_eq!(step.state, "succeeded");
    let receipt = step.bibliography.as_ref().unwrap();
    assert!(receipt
        .database_searches
        .iter()
        .all(|s| s.status == SearchStatus::Succeeded
            && s.pages_read == 1
            && s.returned == 1
            && s.added == 1));
    assert_eq!(
        kagent_core::agent::mixed::source_urls(&plan.steps),
        ["https://openalex.org/W2", DOI]
    );
}

#[tokio::test]
async fn plan_adapter_selects_specialized_paper_indexes_and_respects_their_date_support() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let mut work = MixedWork {
        plan_id: ID.into(),
        ordinal: 1,
        kind: "literature".into(),
        topic: "graph learning".into(),
        goal: "compare experiments".into(),
        requested_on: "2026-12-11".parse().unwrap(),
        project: "project".into(),
        host: String::new(),
        workdir: String::new(),
        helper: String::new(),
    };
    fn page(id: &str, args: &serde_json::Value) -> serde_json::Value {
        assert_eq!(args, &serde_json::json!({"query":"graph learning"}));
        let (record_id, url) = match id {
            "arxiv" => ("2410.12345", "https://arxiv.org/abs/2410.12345"),
            "doaj" => (
                "1123456789abcdef0123456789abcdef",
                "https://doaj.org/article/1123456789abcdef0123456789abcdef",
            ),
            "nasa-ntrs" => ("20240012345", "https://ntrs.nasa.gov/citations/20240012345"),
            _ => panic!("unexpected paper index {id}"),
        };
        serde_json::json!({"records":[{"id":record_id,"title":"Research article","url":url}],"total":1,"has_more":false})
    }
    for database in [Database::Arxiv, Database::Doaj, Database::NasaNtrs] {
        let rows = research::sources::SEARCH_PAGE_FIXTURE
            .scope(page, research::plan_bibliography(&work, &store, database))
            .await
            .unwrap();
        let mut receipt = kagent_core::agent::mixed::Bibliography::new(vec![database]);
        receipt.record_page(database, Ok(rows));
        assert_eq!(receipt.database_searches[0].added, 1);
        assert_eq!(receipt.records[0].providers, [database]);
    }
    work.goal = "只查近三年的研究".into();
    for database in [Database::Arxiv, Database::Doaj, Database::NasaNtrs] {
        let error = research::sources::SEARCH_PAGE_FIXTURE
            .scope(
                |_, _| panic!("query must not run without the requested date filter"),
                research::plan_bibliography(&work, &store, database),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains(database.label()) && error.contains("未提供按发表年份筛选"),
            "{error}"
        );
    }
}
