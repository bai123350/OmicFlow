use super::*;

const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"urban energy"},"subquestions":["electricity","costs"]}"#;
const REQUEST: &str =
    "只从 Crossref 和 OpenAlex 检索 urban energy 论文。比较 electricity 和 costs。只列题录。";

fn page(source: &str, args: &Value) -> Value {
    let label = args["query"].as_str().unwrap();
    let id = if label.ends_with("costs") { 2 } else { 1 };
    let (key, url) = match source {
        "crossref" => (
            format!("10.1234/topic{id}"),
            format!("https://doi.org/10.1234/topic{id}"),
        ),
        "openalex" => (
            format!("W12345678{id}"),
            format!("https://openalex.org/W12345678{id}"),
        ),
        _ => panic!("unapproved {source}"),
    };
    json!({"records":[{"id":key,"title":label,"url":url,"detail":null}],"total":1,"has_more":false})
}

#[tokio::test]
async fn opt_in_workers_and_serial_search_keep_identical_citations() {
    let mut results = Vec::new();
    for mode in ["", "并行分题检索。"] {
        let review = configured(4).await;
        let model = review.model(vec![ROUTE]);
        let turn = SEARCH_PAGE_FIXTURE
            .scope(page, review.send(&format!("{REQUEST}{mode}"), FIRST, None))
            .await
            .unwrap();
        assert_eq!(turn.agent_run.unwrap().tool_calls, 4, "{}", turn.answer);
        let tool = turn.research_tool.as_ref().unwrap();
        let saved = tool.source_evidence.as_ref().unwrap();
        assert_eq!(saved.facet_trace.as_ref().unwrap().calls.len(), 4);
        assert_eq!(
            turn.answer.contains("按计划顺序合并"),
            !mode.is_empty(),
            "{}",
            turn.answer
        );
        results.push(json!([
            turn.source_urls,
            tool.source_providers,
            saved.facets,
            saved.facet_trace.as_ref().unwrap().calls
        ]));
        assert_eq!(model.join().unwrap().len(), 1);
        assert_no_calls(&review.connector);
    }
    assert_eq!(results[0], results[1]);
}

#[tokio::test]
async fn a_failed_worker_keeps_its_charge_and_retries_only_its_own_slot() {
    let review = configured(4).await;
    let model = review.model(vec![ROUTE]);
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                if source == "openalex" && args["query"] == "urban energy costs" {
                    Value::Null
                } else {
                    page(source, args)
                }
            },
            review.send(&format!("{REQUEST}并行分题检索。"), FIRST, None),
        )
        .await
        .unwrap();
    assert_eq!(first.agent_run.as_ref().unwrap().tool_calls, 4);
    assert!(first.research_tool.as_ref().unwrap().can_continue);
    assert_eq!(first.source_urls.len(), 3);
    let resumed = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "openalex");
                assert_eq!(args["query"], "urban energy costs");
                page(source, args)
            },
            review.send_from("继续检索", NEXT_TURN, None, Some(FIRST)),
        )
        .await
        .unwrap();
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
    assert_eq!(&resumed.source_urls[..3], &first.source_urls);
    assert_eq!(resumed.source_urls.len(), 4);
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_entire_failed_wave_keeps_all_its_retry_coordinates() {
    let review = configured(4).await;
    let model = review.model(vec![ROUTE]);
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| Value::Null,
            review.send(&format!("{REQUEST}并行分题。"), FIRST, None),
        )
        .await
        .unwrap();
    assert_eq!(first.agent_run.as_ref().unwrap().tool_calls, 4);
    assert!(first.source_urls.is_empty());
    assert!(
        first.research_tool.as_ref().unwrap().can_continue,
        "{}",
        first.answer
    );
    let resumed = SEARCH_PAGE_FIXTURE
        .scope(
            page,
            review.send_from("继续检索", NEXT_TURN, None, Some(FIRST)),
        )
        .await
        .unwrap();
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 4);
    assert_eq!(resumed.source_urls.len(), 4);
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn no_low_gain_pause_halfway_through_a_later_wave() {
    let review = configured(12).await;
    let model = review.model(vec![ROUTE]);
    let turn=SEARCH_PAGE_FIXTURE.scope(|source,args| {
        let mut result=page(source,args);
        let offset=args["page_index"].as_u64().unwrap_or(0);
        let unique=source=="openalex" && ((offset==1 && args["query"]=="urban energy costs")
                  || (offset==2 && args["query"]=="urban energy electricity"));
        if unique {
            let id=format!("W45678912{offset}");
            result["records"][0]["id"]=json!(id);
            result["records"][0]["url"]=json!(format!("https://openalex.org/{id}"));
        }
        result["has_more"]=json!(true);
        result["total"]=json!(50);
        result
    },review.send("只从 Crossref 和 OpenAlex 检索 urban energy 论文，至少6篇。比较 electricity 和 costs。只列题录。",FIRST,None)).await.unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 11, "{}", turn.answer);
    assert_eq!(turn.source_urls.len(), 6);
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}
