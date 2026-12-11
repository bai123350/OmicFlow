use super::*;
use serde_json::json;

#[test]
fn bearer_echo_is_identified_in_decoded_response_keys_and_nested_arrays() {
    let token = "fixture-\"local";
    let response: serde_json::Value =
        serde_json::from_str(r#"{"content":[{"text":"Bearer fixture-\u0022local"}]}"#).unwrap();
    assert!(transport::echoes_token(&response, token));
    assert!(transport::echoes_token(&json!({(token):"sample"}), token));
    assert!(!transport::echoes_token(
        &json!({"title":"plain result"}),
        token
    ));
}

fn definition(name: &str) -> serde_json::Value {
    json!({"name":name,"description":"Search indexed publications","annotations":{"readOnlyHint":true},
        "inputSchema":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}})
}

async fn register_search_fixture(store: &ChatStore, project: &str, endpoint: String) {
    let project = project.to_owned();
    let profile = Profile {
        id: "local-index".into(),
        title: "Local fixture".into(),
        endpoint,
        revision: 1,
        enabled: true,
        tools: catalog::tools(vec![definition("search_papers")]).unwrap(),
        approved: ["search_papers".into()].into_iter().collect(),
        has_token: false,
    };
    store
        .run(move |conn| {
            init(&conn)?;
            conn.execute(
                "INSERT INTO custom_research_mcp VALUES(?1,?2,1,?3)",
                params![
                    project,
                    profile.id,
                    serde_json::to_string(&profile).unwrap()
                ],
            )
            .map_err(|error| error.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
}

pub(crate) async fn approved_search_fixture(
    store: &ChatStore,
    project: &str,
    record: serde_json::Value,
) -> std::thread::JoinHandle<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    register_search_fixture(
        store,
        project,
        format!("http://{}/mcp", listener.local_addr().unwrap()),
    )
    .await;
    std::thread::spawn(move || {
        for (method, result) in [
            (
                "initialize",
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
            ),
            ("notifications/initialized", serde_json::Value::Null),
            ("tools/list", json!({"tools":[definition("search_papers")]})),
            (
                "tools/call",
                json!({"structuredContent":{"records":[record]}}),
            ),
        ] {
            models::mock_exchange(&listener, "200 OK", |_, rpc| {
                assert_eq!(rpc["method"], method);
                if method == "tools/call" {
                    assert_eq!(
                        rpc["params"],
                        json!({"name":"search_papers","arguments":{"query":"sleep"}})
                    );
                }
                json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}).to_string()
            });
        }
    })
}

#[test]
fn approval_requires_a_fixed_keyword_search_with_read_only_annotations() {
    let accepted = definition("search_papers");
    let approved = catalog::tools(vec![accepted.clone()]).unwrap().remove(0);
    assert!(approved.eligible);
    for (pointer, replacement) in [
        ("/name", json!("write_paper")),
        ("/annotations/readOnlyHint", json!(false)),
        (
            "/annotations",
            json!({"readOnlyHint":true,"destructiveHint":"false"}),
        ),
        (
            "/annotations",
            json!({"readOnlyHint":true,"destructiveHint":true}),
        ),
        ("/inputSchema/required", json!(["query", "url"])),
        ("/inputSchema/properties/query/type", json!("object")),
    ] {
        let mut item = accepted.clone();
        *item.pointer_mut(pointer).unwrap() = replacement;
        assert!(
            !catalog::tools(vec![item]).unwrap()[0].eligible,
            "{pointer}"
        );
    }
    let mut updated = accepted.clone();
    updated["description"] = json!("Updated semantics");
    assert_ne!(
        approved.fingerprint,
        catalog::tools(vec![updated]).unwrap()[0].fingerprint
    );
    assert!(catalog::tools(vec![accepted.clone(), accepted]).is_err());
}

#[test]
fn endpoint_excludes_credentials_fragments_and_plaintext_except_numeric_loopback() {
    for url in [
        "https://index.example/mcp",
        "http://127.0.0.1:1234/mcp",
        "http://[::1]/mcp",
    ] {
        assert!(endpoint(url).is_ok(), "{url}");
    }
    for url in [
        "https://u:index@index.example/mcp",
        "http://index.example/mcp",
        "http://localhost/mcp",
        "http://127.1/mcp",
        "http://2130706433/mcp",
        "https://index.example/mcp?key=sample",
        "https://index.example/mcp#private",
        "file:///tmp/data",
        "https://index.example/a b",
    ] {
        assert!(endpoint(url).is_err(), "{url}");
    }
}

#[test]
fn results_are_bounded_cite_supported_records_and_skip_non_text_blocks() {
    let item = json!({"title":" Sample record ","abstract":" short\nsummary ","doi":"10.1000/xyz","url":"https://private.example/write"});
    let rows = catalog::hits(json!({"structuredContent":{"results":vec![item;9]}})).unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].title, "Sample record");
    assert!(rows[0].is_abstract);
    assert_eq!(rows[0].excerpt.as_deref(), Some("short summary"));
    assert_eq!(rows[0].url.as_deref(), Some("https://doi.org/10.1000/xyz"));
    let rows = catalog::hits(
        json!({"content":[{"type":"image","data":"a"},{"type":"text","text":"Observed text"}]}),
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].is_abstract);
    assert_eq!(rows[0].excerpt.as_deref(), Some("Observed text"));
    assert!(catalog::hits(json!({"isError":true,"content":[]})).is_err());
}

#[test]
fn only_a_readable_structured_abstract_counts_as_an_abstract() {
    let records = json!([
        {"title":"A","abstract":"Actual abstract","summary":"Catalog summary","description":"Catalog description"},
        {"title":"B","abstract":"  ","summary":"Summary only"},
        {"title":"C","abstract":"[No abstract available]","description":"Description only"},
        {"title":"D","abstract":null}
    ]);
    let rows = catalog::hits(json!({"structuredContent":{"records":records}})).unwrap();
    let observed: Vec<_> = rows
        .iter()
        .map(|row| (row.is_abstract, row.excerpt.as_deref()))
        .collect();
    assert_eq!(
        observed,
        [
            (true, Some("Actual abstract")),
            (false, Some("Summary only")),
            (false, Some("Description only")),
            (false, None),
        ]
    );
}

#[test]
fn settings_are_scoped_and_revision_checked() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let p = Profile {
        id: uuid::Uuid::new_v4().to_string(),
        title: "Fixture".into(),
        endpoint: "https://index.example/mcp".into(),
        revision: 1,
        enabled: false,
        tools: Vec::new(),
        approved: Default::default(),
        has_token: false,
    };
    conn.execute(
        "INSERT INTO custom_research_mcp VALUES(?1,?2,1,?3)",
        params!["a", p.id, serde_json::to_string(&p).unwrap()],
    )
    .unwrap();
    assert!(rows(&conn, "b").unwrap().is_empty());
    assert!(update(&mut conn, "b", &p.id, 1, |_| Ok(())).is_err());
    let current = update(&mut conn, "a", &p.id, 1, |p| {
        p.title = "Renamed".into();
        Ok(())
    })
    .unwrap();
    assert_eq!(current.revision, 2);
    assert!(update(&mut conn, "a", &p.id, 1, |_| Ok(())).is_err());
    assert_eq!(one(&conn, "a", &p.id).unwrap().title, "Renamed");
}

#[tokio::test]
async fn changing_or_revoking_approval_invalidates_an_inflight_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().to_owned());
    let defs =
        catalog::tools(vec![definition("search_papers"), definition("edit_record")]).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let profile = Profile {
        id: id.clone(),
        title: "Fixture".into(),
        endpoint: "https://index.example/mcp".into(),
        revision: 1,
        enabled: true,
        tools: defs,
        approved: ["search_papers".into()].into_iter().collect(),
        has_token: false,
    };
    store
        .run(move |conn| {
            init(&conn)?;
            conn.execute(
                "INSERT INTO custom_research_mcp VALUES('one',?1,1,?2)",
                params![profile.id, serde_json::to_string(&profile).unwrap()],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(active(&store, None).await.unwrap().is_empty());
    assert!(active(&store, Some("two")).await.unwrap().is_empty());
    let selection = active(&store, Some("one")).await.unwrap();
    assert_eq!(selection.len(), 1);
    let tool = &selection[0];
    assert_eq!(tool.source, format!("mcp:{id}:search_papers"));
    assert!(tool.current().await.is_ok());
    store
        .run(move |mut conn| {
            update(&mut conn, "one", &id, 1, |p| {
                p.enabled = false;
                Ok(())
            })?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(tool.current().await.is_err());
    assert!(active(&store, Some("one")).await.unwrap().is_empty());
}

#[tokio::test]
async fn searches_only_an_unchanged_tool_with_the_public_query_and_closes_each_session() {
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().to_owned());
    register_search_fixture(&store, "project", address).await;
    let server = tokio::spawn(async move {
        let mut round = 0;
        let mut calls = Vec::new();
        while round < 2 {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut first = String::new();
            stream.read_line(&mut first).await.unwrap();
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                assert!(!lower.starts_with("authorization:"));
                if let Some(n) = lower.strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
            }
            let mut buffer = vec![0; len];
            stream.read_exact(&mut buffer).await.unwrap();
            let mut extra = "";
            let response = if first.starts_with("DELETE /mcp ") {
                round += 1;
                String::new()
            } else {
                assert!(first.starts_with("POST /mcp "));
                let rpc: serde_json::Value = serde_json::from_slice(&buffer).unwrap();
                let result = match rpc["method"].as_str().unwrap() {
                    "initialize" => {
                        extra = "mcp-session-id: fixture\r\n";
                        json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}})
                    }
                    "notifications/initialized" => serde_json::Value::Null,
                    "tools/list" => {
                        let mut item = definition("search_papers");
                        if round > 0 {
                            item["description"] = json!("Changed after approval");
                        }
                        json!({"tools":[item]})
                    }
                    "tools/call" => {
                        calls.push(rpc["params"].clone());
                        json!({"structuredContent":{"items":[{"title":"Evidence from fixture"}]}})
                    }
                    other => panic!("unexpected method {other}"),
                };
                if result.is_null() {
                    String::new()
                } else {
                    json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}).to_string()
                }
            };
            let status = if response.is_empty() {
                "202 Accepted"
            } else {
                "200 OK"
            };
            let headers=format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n",response.len());
            stream
                .get_mut()
                .write_all(headers.as_bytes())
                .await
                .unwrap();
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
            stream.get_mut().shutdown().await.unwrap();
        }
        calls
    });
    let tool = active(&store, Some("project")).await.unwrap().remove(0);
    let hits = tool.search("graph datasets").await.unwrap();
    assert_eq!(hits[0].title, "Evidence from fixture");
    let error = tool.search("graph datasets").await.err().unwrap();
    assert!(error.contains("远端工具声明已变化"));
    let calls = tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        calls,
        vec![json!({"name":"search_papers","arguments":{"query":"graph datasets"}})]
    );
}
