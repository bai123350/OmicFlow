use super::*;
use tokio::io::{duplex, split, DuplexStream, ReadHalf, WriteHalf};

type Endpoint = Wire<BufReader<ReadHalf<DuplexStream>>, WriteHalf<DuplexStream>>;

fn wire(stream: DuplexStream) -> Endpoint {
    let (input, output) = split(stream);
    Wire {
        input: BufReader::new(input),
        output,
        sequence: 0,
    }
}

async fn ready(peer: &mut Endpoint) -> Value {
    let initialize = peer.read().await.unwrap();
    assert_eq!(initialize["method"], "initialize");
    assert_eq!(initialize["params"]["clientCapabilities"], json!({}));
    peer.send(json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}})).await.unwrap();
    let create = peer.read().await.unwrap();
    assert_eq!(create["method"], "session/new");
    assert!(Path::new(create["params"]["cwd"].as_str().unwrap()).is_absolute());
    assert_eq!(create["params"]["mcpServers"], json!([]));
    peer.send(json!({"jsonrpc":"2.0","id":create["id"],"result":{"sessionId":"s-1"}}))
        .await
        .unwrap();
    let prompt = peer.read().await.unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["sessionId"], "s-1");
    prompt
}

#[tokio::test]
async fn reads_text_in_order_and_declines_agent_permission_and_client_methods() {
    let (a, b) = duplex(4096);
    let (mut client, mut peer) = (wire(a), wire(b));
    let (_tx, stop) = watch::channel(false);
    let path = std::env::temp_dir();
    let (reply, ()) = tokio::join!(
        client.turn(&path, json!([{"type":"text","text":"hello"}]), stop),
        async {
            let prompt = ready(&mut peer).await;
            assert_eq!(prompt["params"]["prompt"][0]["text"], "hello");
            for (method, id) in [
                ("session/request_permission", 3),
                ("fs/read_text_file", 4),
                ("terminal/create", 5),
            ] {
                peer.send(
                    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"sessionId":"s-1"}}),
                )
                .await
                .unwrap();
                let response = peer.read().await.unwrap();
                assert_eq!(response["id"], id);
                if id == 3 {
                    assert_eq!(response["result"]["outcome"]["outcome"], "cancelled");
                } else {
                    assert_eq!(response["error"]["code"], -32601);
                }
            }
            for (kind, part) in [
                ("agent_message_chunk", "first "),
                ("agent_thought_chunk", "hidden"),
                ("agent_message_chunk", "second"),
            ] {
                peer.send(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1",
            "update":{"sessionUpdate":kind,"content":{"type":"text","text":part}}}}),
                )
                .await
                .unwrap();
            }
            peer.send(
                json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}),
            )
            .await
            .unwrap();
        }
    );
    let reply = reply.unwrap();
    assert_eq!(reply.reason, "end_turn");
    assert_eq!(reply.text, "first second");
}

#[tokio::test]
async fn stop_sends_cancel_and_keeps_text_already_received() {
    let (a, b) = duplex(4096);
    let (mut client, mut peer) = (wire(a), wire(b));
    let (tx, stop) = watch::channel(false);
    let path = std::env::temp_dir();
    let (reply, ()) = tokio::join!(client.turn(&path, json!([]), stop), async {
        ready(&mut peer).await;
        peer.send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial"}}}})).await.unwrap();
        peer.send(json!({"jsonrpc":"2.0","id":"sync","method":"terminal/create","params":{}}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["id"], "sync");
        tx.send_replace(true);
        assert_eq!(
            peer.read().await.unwrap(),
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-1"}})
        );
    });
    let reply = reply.unwrap();
    assert_eq!(reply.reason, "cancelled");
    assert_eq!(reply.text, "partial");
}

#[tokio::test]
async fn rejects_foreign_session_output_and_stops_reported_tool_activity() {
    for (id, kind) in [("foreign", "agent_message_chunk"), ("s-1", "tool_call")] {
        let (a, b) = duplex(4096);
        let (mut client, mut peer) = (wire(a), wire(b));
        let (_tx, stop) = watch::channel(false);
        let path = std::env::temp_dir();
        let (reply, ()) = tokio::join!(client.turn(&path, json!([]), stop), async {
            ready(&mut peer).await;
            peer.send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":id,"update":{"sessionUpdate":kind}}})).await.unwrap();
            if kind == "tool_call" {
                assert_eq!(peer.read().await.unwrap()["method"], "session/cancel");
            }
        });
        assert!(reply.is_err());
    }
}

#[tokio::test]
async fn rejects_incompatible_protocol_and_unmatched_response_id() {
    for (id, version) in [(1, 2), (9, 1)] {
        let (a, b) = duplex(512);
        let (mut client, mut peer) = (wire(a), wire(b));
        let (response, ()) = tokio::join!(client.initialize(), async {
            peer.read().await.unwrap();
            peer.send(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":version,"agentCapabilities":{}}})).await.unwrap();
        });
        assert!(response.is_err());
    }
}

#[tokio::test]
async fn accepts_omitted_capabilities_but_rejects_malformed_supplied_capabilities() {
    for supplied in [None, Some(Value::Null), Some(json!(false)), Some(json!([]))] {
        let valid = supplied.is_none();
        let mut result = json!({"protocolVersion":1});
        if let Some(capabilities) = supplied {
            result["agentCapabilities"] = capabilities;
        }
        let (a, b) = duplex(512);
        let (mut client, mut peer) = (wire(a), wire(b));
        let (response, ()) = tokio::join!(client.initialize(), async {
            let request = peer.read().await.unwrap();
            peer.send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
                .await
                .unwrap();
        });
        assert_eq!(response.is_ok(), valid);
    }
}
