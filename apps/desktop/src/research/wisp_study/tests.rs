use super::*;
use crate::models::catalog::ModelProvider;
use tokio::io::{duplex, split, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const LIBRARY: &str = "L-1200-0123456789abcdef";

#[tokio::test]
async fn extension_process_keeps_configuration_while_isolating_model_credentials() {
    const STAGE: &str = "OMICFLOW_TEST_WISP_ENV_STAGE";
    const SETTING: &str = "OMICFLOW_WISP_STUDY";
    const FIXTURE: &str = "synthetic-wisp-setting";
    const SYNTHETIC_KEY: &str = "synthetic-model-key";
    const TEST: &str =
        "research::wisp_study::tests::extension_process_keeps_configuration_while_isolating_model_credentials";

    let executable = std::env::current_exe().unwrap();
    let stage = std::env::var(STAGE);
    let mut command = match stage.as_deref() {
        Ok("extension") => {
            assert!(std::env::var(SETTING).is_ok_and(|value| value == FIXTURE));
            for provider in ModelProvider::ALL {
                assert!(
                    std::env::var_os(provider.key_env()).is_none(),
                    "{} was inherited by the extension",
                    provider.key_env()
                );
            }
            return;
        }
        Ok("configured") => {
            let mut command = command_without_model_keys(&executable);
            command.env(STAGE, "extension");
            command
        }
        _ => {
            let mut command = Command::new(&executable);
            command.env(STAGE, "configured").env(SETTING, FIXTURE);
            for provider in ModelProvider::ALL {
                command.env(provider.key_env(), SYNTHETIC_KEY);
            }
            command
        }
    };
    let output = command.args(["--exact", TEST]).output().await.unwrap();
    let log = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && log.contains("1 passed"),
        "WispStudy environment probe failed: {log}"
    );
    if stage.as_deref() == Ok("configured") {
        for provider in ModelProvider::ALL {
            assert!(std::env::var(provider.key_env()).is_ok_and(|value| value == SYNTHETIC_KEY));
        }
    }
}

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
