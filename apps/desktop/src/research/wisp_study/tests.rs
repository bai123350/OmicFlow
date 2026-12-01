use super::*;
use tokio::io::{duplex, split, AsyncBufReadExt, AsyncWriteExt, BufReader};

const LIBRARY: &str = "L-1200-0123456789abcdef";

fn startup(libraries: Value) -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo":{"name":"OmicFlow","version":env!("CARGO_PKG_VERSION")}
            }),
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"wisp-study"}}),
        ),
        ("notifications/initialized", Value::Null, Value::Null),
        (
            "tools/list",
            json!({}),
            json!({"tools":[
                {"name":"list_libraries","annotations":{"readOnlyHint":true}},
                {"name":"search_fulltext","annotations":{"readOnlyHint":true}},
                {"name":"list_papers","annotations":{"readOnlyHint":true}},
                {"name":"delete_library","annotations":{"readOnlyHint":true}}
            ]}),
        ),
        (
            "tools/call",
            json!({"name":"list_libraries","arguments":{}}),
            json!({"structuredContent":{"libraries":libraries}}),
        ),
    ]
}

async fn exchange(requests: Vec<(&str, Value, Value)>) -> Result<Vec<Evidence>, String> {
    let (client, server) = duplex(8192);
    let (client_input, client_output) = split(client);
    let (server_input, mut server_output) = split(server);
    let mut incoming = BufReader::new(server_input).lines();
    let fixture = async {
        for (method, params, result) in requests {
            let request: Value =
                serde_json::from_str(&incoming.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            assert_eq!(request["params"], params);
            if result.is_null() {
                assert!(request.get("id").is_none());
            } else {
                let response = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
                server_output
                    .write_all(format!("{response}\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
        assert!(incoming.next_line().await.unwrap().is_none());
    };
    let (result, _) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            search_stream(
                BufReader::new(client_input),
                client_output,
                LIBRARY,
                "graph learning"
            ),
            fixture
        )
    })
    .await
    .unwrap();
    result
}

#[tokio::test]
async fn searches_the_bound_library_and_keeps_only_page_evidence() {
    let mut requests =
        startup(json!([{"id":LIBRARY,"name":"Private library name"},{"id":"L-other"}]));
    requests.push((
        "tools/call",
        json!({"name":"search_fulltext","arguments":{"library":LIBRARY,"query":"graph learning","limit":5}}),
        json!({"structuredContent":{"hits":[{
            "paperId":"P-42-example","title":"Graph learning","snippet":"A test result.","page":4,
            "path":"private.pdf","url":"https://example.test/untrusted"
        }]}}),
    ));
    let evidence = exchange(requests).await.unwrap();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].id, "P-42-example");
    assert_eq!(evidence[0].title, "Graph learning");
    assert_eq!(evidence[0].text.as_deref(), Some("A test result."));
    assert_eq!(evidence[0].page, Some(4));
}

#[tokio::test]
async fn empty_fulltext_falls_back_to_titles_and_library_names_do_not_match_ids() {
    let missing = startup(json!([{"id":"L-other","name":LIBRARY}]));
    assert!(exchange(missing)
        .await
        .err()
        .unwrap()
        .contains("未找到项目绑定的文献库"));

    let mut requests = startup(json!([{"id":LIBRARY}]));
    requests.extend([
        (
            "tools/call",
            json!({"name":"search_fulltext","arguments":{"library":LIBRARY,"query":"graph learning","limit":5}}),
            json!({"structuredContent":{"hits":[]}}),
        ),
        (
            "tools/call",
            json!({"name":"list_papers","arguments":{"library":LIBRARY,"query":"graph learning","limit":5}}),
            json!({"structuredContent":{"papers":[{"id":"P-42-metadata","title":"Graph learning","abstract":"Not sent to the model"}]}}),
        ),
    ]);
    let evidence = exchange(requests).await.unwrap();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].id, "P-42-metadata");
    assert_eq!(evidence[0].page, None);
    assert_eq!(evidence[0].text, None);
}
