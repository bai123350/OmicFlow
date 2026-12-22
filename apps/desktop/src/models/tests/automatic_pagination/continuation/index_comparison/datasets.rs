use super::*;
use kagent_core::agent::research_loop::{BatchResult, ResearchToolStatus};

mod followup;
mod geo;
mod quota;

const QUESTION: &str = "找单细胞、空转、空间蛋白、gwas等组学相关数据集";
const LABELS: [&str; 4] = ["单细胞", "空转", "空间蛋白", "gwas"];
const TERMS: [&str; 4] = [
    "single-cell",
    "spatial transcriptomics",
    "spatial proteomics",
    "GWAS",
];

fn expected_query(source: &str, term: &str) -> String {
    if source == "datacite" && term == "single-cell" {
        r#"titles.title:("single-cell" AND (transcriptomics OR proteomics OR genomics OR "RNA-seq" OR "RNA sequencing" OR "multi-omics"))"#.into()
    } else if source == "datacite" {
        format!("titles.title:\"{term}\"")
    } else {
        term.to_owned()
    }
}

fn cites_topic(answer: &str, label: &str, id: usize) -> bool {
    answer.lines().any(|line| {
        (line.contains(label) || (label == "空转" && line.contains("空间转录")))
            && line.contains(&format!("[{id}]"))
    })
}

fn dataset(source: &str, args: &Value) -> Value {
    let query = args["query"].as_str().unwrap();
    let index = TERMS
        .iter()
        .position(|term| expected_query(source, term).eq_ignore_ascii_case(query))
        .unwrap_or_else(|| panic!("unexpected dataset query: {args}"));
    let doi = format!("10.1234/omics-{}", index + 1);
    json!({"records":[{
        "id": doi, "title": format!("{} reference dataset", if index == 0 { "single-cell transcriptomics" } else { TERMS[index] }),
        "url": format!("https://doi.org/{doi}")
    }], "has_more":false, "total":1})
}

async fn search(review: &Review, question: &str, fixture: fn(&str, &Value) -> Value) -> ChatTurn {
    let turn = SEARCH_PAGE_FIXTURE
        .scope(fixture, review.send(question, FIRST, None))
        .await
        .unwrap();
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
    assert_eq!(turn.agent_run.unwrap().iterations, 0);
    turn
}

#[tokio::test]
async fn omics_dataset_queries_and_numbered_results_survive_reopening_chat() {
    let review = configured(8).await;
    let turn = search(&review, QUESTION, |source, args| {
        assert_eq!(source, "datacite");
        dataset(source, args)
    })
    .await;
    assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
    assert_eq!(turn.source_urls.len(), 4);
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    let saved = chat.history().last().unwrap();
    assert_eq!(saved.answer, turn.answer);
    assert_eq!(saved.source_urls, turn.source_urls);
    let searches = &saved.research_tool.as_ref().unwrap().database_searches;
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].database, "datacite");
    assert_eq!(searches[0].batches.len(), 4);
    let answer = saved.answer.to_ascii_lowercase();
    for (i, label) in LABELS.iter().enumerate() {
        let id = i + 1;
        let batch = &searches[0].batches[i];
        assert!(
            batch
                .query
                .eq_ignore_ascii_case(&expected_query("datacite", TERMS[i])),
            "{batch:?}"
        );
        assert_eq!(batch.result, BatchResult::Succeeded { returned: 1 });
        assert_eq!(
            saved.source_urls[i],
            format!("https://doi.org/10.1234/omics-{id}")
        );
        assert!(cites_topic(&answer, label, id), "{answer}");
    }
}

#[tokio::test]
async fn omics_search_excludes_unrelated_single_cell_measurements() {
    let review = configured(4).await;
    let turn = search(&review, "找单细胞、空转、空间蛋白、 gwas等组学相关数据集", |source, args| {
        if args["query"].as_str().unwrap().contains("single-cell") {
            return json!({"records":[
                {"id":"1","title":"Single-cell patch-clamp electrophysiology","url":"https://doi.org/10.1234/ephys"},
                {"id":"2","title":"Single-cell RNA sequencing","url":"https://doi.org/10.1234/rna"},
                {"id":"3","title":"Single-cell proteomics of mouse kidney","url":"https://doi.org/10.1234/proteins"}
            ],"has_more":false,"total":3});
        }
        dataset(source, args)
    }).await;
    assert!(!turn.answer.contains("electrophysiology"));
    assert_eq!(turn.source_urls.len(), 5);
    assert!(cites_topic(&turn.answer, "单细胞", 1) && cites_topic(&turn.answer, "单细胞", 2));
}

#[tokio::test]
async fn dataset_fallback_queries_only_the_missing_topic() {
    let review = configured(8).await;
    let turn = search(&review, QUESTION, |source, args| {
        if args["query"]
            .as_str()
            .unwrap()
            .eq_ignore_ascii_case(&expected_query(source, "GWAS"))
        {
            if source == "datacite" {
                return json!({"records":[], "has_more":false, "total":0});
            }
            assert_eq!(source, "zenodo");
        } else {
            assert_eq!(source, "datacite");
        }
        dataset(source, args)
    })
    .await;
    assert_eq!(turn.agent_run.unwrap().tool_calls, 5);
    assert_eq!(turn.source_urls.len(), 4);
    assert_eq!(providers(&turn, 4), ["zenodo"]);
}

#[tokio::test]
async fn dataset_page_budget_preserves_partial_results() {
    let review = configured(2).await;
    let turn = search(&review, QUESTION, |source, args| {
        assert_eq!(source, "datacite");
        dataset(source, args)
    })
    .await;
    let run = turn.agent_run.unwrap();
    assert_eq!(run.tool_calls, 2);
    assert_eq!(run.stop_reason, StopReason::SearchPageLimit);
    assert_eq!(turn.source_urls.len(), 2);
}

#[tokio::test]
async fn empty_dataset_search_respects_an_explicit_single_repository() {
    let review = configured(8).await;
    let question = format!("只查 DataCite，{QUESTION}");
    let turn = search(&review, &question, |source, _| {
        assert_eq!(source, "datacite");
        json!({"records":[], "has_more":false, "total":0})
    })
    .await;
    assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
    assert!(turn.source_urls.is_empty());
    assert_eq!(
        turn.research_tool.unwrap().status,
        ResearchToolStatus::NoResults
    );
    assert!(turn.answer.contains("数据集"), "{}", turn.answer);
}

#[tokio::test]
async fn offline_dataset_requests_do_not_reach_a_remote_model_or_index() {
    let review = configured(4).await;
    let result = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("offline request reached a dataset repository"),
            review.send("找本地的单细胞数据集，不要联网", FIRST, None),
        )
        .await;
    assert!(result.unwrap_err().contains("公开"));
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn model_routed_comparison_keeps_the_limit_and_synthesizes_only_matching_records() {
    let review = configured(4).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"datacite","query":"GWAS"}}"#,
        r#"{"answer":"候选 A [1] 与候选 B [2]。"}"#,
    ]);
    let turn = SEARCH_PAGE_FIXTURE.scope(|_, _| {
        let records = ["Unrelated", "GWAS A", "GWAS A", "GWAS B", "GWAS C"]
            .into_iter().enumerate().map(|(i,title)| {
                json!({"id":i.to_string(), "title":title, "url":format!("https://doi.org/10.1234/test-{i}")})
            }).collect::<Vec<_>>();
        json!({"records":records,"has_more":false,"total":5})
    }, review.send("在 DataCite 检索 GWAS 数据集，最多 2 条题录并比较", FIRST, None)).await.unwrap();
    assert_eq!(
        turn.source_urls,
        [
            "https://doi.org/10.1234/test-1",
            "https://doi.org/10.1234/test-3"
        ]
    );
    assert!(
        turn.answer.contains("候选 A [1] 与候选 B [2]"),
        "{}",
        turn.answer
    );
    assert_eq!(
        model.join().unwrap()[1]["context"]["observations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn failed_dataset_attempt_is_visible_alongside_the_successful_topic() {
    let review = configured(2).await;
    let turn = search(
        &review,
        "只查 DataCite，找单细胞、空转数据集",
        |source, args| {
            if args["query"] == "titles.title:\"single-cell\"" {
                return json!({"malformed":true});
            }
            dataset(source, args)
        },
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
    assert_eq!(
        turn.research_tool.unwrap().status,
        ResearchToolStatus::Failed
    );
    assert!(turn.answer.contains("查询失败") && turn.answer.contains("spatial transcriptomics"));
    assert_eq!(turn.source_urls.len(), 1);
}

#[tokio::test]
#[ignore = "queries public dataset repositories without a model"]
async fn live_omics_dataset_search() {
    let review = configured(8).await;
    let turn = tokio::time::timeout(
        Duration::from_secs(180),
        review.run_turn(QUESTION, FIRST, None, None),
    )
    .await
    .expect("public dataset search timed out")
    .expect("dataset turn failed");
    eprintln!("{}", turn.answer);
    let tool = turn
        .research_tool
        .as_ref()
        .expect("missing dataset receipt");
    eprintln!("{:#?}", tool.database_searches);
    assert_no_calls(&review.provider);
    let run = turn.agent_run.unwrap();
    assert_eq!(run.iterations, 0);
    assert!((4..=8).contains(&run.tool_calls));
    let answer = turn.answer.to_ascii_lowercase();
    for (label, term) in LABELS.into_iter().zip(TERMS) {
        let traced = tool.source_providers.iter().any(|row| {
            cites_topic(&answer, label, row.id)
                && turn
                    .source_urls
                    .get(row.id - 1)
                    .is_some_and(|url| url.starts_with("https://") && turn.answer.contains(url))
                && tool.database_searches.iter().any(|search| {
                    row.providers.contains(&search.database)
                        && search.batches.iter().any(|batch| {
                            batch
                                .query
                                .eq_ignore_ascii_case(&expected_query(&search.database, term))
                                && matches!(batch.result, BatchResult::Succeeded { returned: 1.. })
                        })
                })
        });
        assert!(traced, "no traceable dataset for {label}");
    }
}
