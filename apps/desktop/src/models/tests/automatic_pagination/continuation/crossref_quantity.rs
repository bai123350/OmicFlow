use super::*;
use std::io::{BufRead, BufReader, Write};

const QUESTION: &str = "调研文献：liver cancer，只要 7 篇";
const FINISH_WITH_ONE: &str = r#"{"action":"finish","summary":"所得书目见 [1]。"}"#;

async fn run_query(windows: Vec<(u64, usize, Vec<u32>)>) {
    let review = Review::configured().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting("agent", AgentSettings::default())
        .await
        .unwrap();
    let endpoint = format!("http://{}/works", review.connector.local_addr().unwrap());
    let listener = review.connector.try_clone().unwrap();
    let count = windows.len();
    let server = thread::spawn(move || {
        for (offset, rows, raw_ids) in windows {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            let url = reqwest::Url::parse("http://localhost")
                .unwrap()
                .join(headers.split_whitespace().nth(1).unwrap())
                .unwrap();
            let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(params["query.bibliographic"], "liver cancer");
            assert_eq!(params["rows"], rows.to_string());
            assert_eq!(
                params
                    .get("offset")
                    .map(|n| n.parse().unwrap())
                    .unwrap_or(0_u64),
                offset
            );
            let items: Vec<_> = raw_ids
                .into_iter()
                .map(
                    |id| json!({"title":[format!("Paper {id}")],"DOI":format!("10.1234/test{id}")}),
                )
                .collect();
            let body = json!({"status":"ok","message-type":"work-list","message":{"items":items,"total-results":100}}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    let mut decisions = vec![r#"{"action":"read_next"}"#];
    decisions.extend(std::iter::repeat_n(FINISH_WITH_ONE, count));
    let model = review.model(decisions);
    let turn = crate::research::CROSSREF_ENDPOINT
        .scope(endpoint, review.send(QUESTION, FIRST, None))
        .await
        .unwrap();
    server.join().unwrap();
    let requests = model.join().unwrap();
    assert!(requests.iter().all(|r| r["question"] == QUESTION));
    assert_eq!(turn.user, QUESTION);
    assert_eq!(turn.source_urls.len(), 7);
    let searches = json!(turn.research_tool.unwrap().database_searches);
    let batches = &searches[0]["batches"];
    assert_eq!(batches[0]["query"], "liver cancer");
    assert_eq!(batches[count - 1]["page"], count);
    assert!(batches[count - 1]["filters"]
        .as_str()
        .unwrap()
        .contains("最多 2 条"));
    assert!(turn.answer.contains("[7] Paper 7") && !turn.answer.contains("[8]"));
    let trace = turn.execution_trace.unwrap();
    let pages: Vec<_> = trace
        .steps
        .iter()
        .filter(|s| s.label.starts_with("Crossref · 调研"))
        .collect();
    assert_eq!(pages.len(), count);
    assert!(pages
        .iter()
        .all(|p| p.label.contains("liver cancer") && !p.label.contains("只要")));
    assert_eq!(pages.last().unwrap().output.matches("DOI：").count(), 2);
    assert!(pages.last().unwrap().output.contains("Paper 7"));
}

#[tokio::test]
async fn explicit_seven_requests_five_then_two_and_records_only_those_rows() {
    run_query(vec![(0, 5, vec![1, 2, 3, 4, 5]), (5, 2, vec![6, 7])]).await;
}

#[tokio::test]
async fn offsets_follow_raw_crossref_records_when_pages_have_duplicates_or_are_short() {
    run_query(vec![
        (0, 5, vec![1, 1, 2, 3, 4]),
        (5, 3, vec![4, 5]),
        (7, 2, vec![6, 7]),
    ])
    .await;
}
