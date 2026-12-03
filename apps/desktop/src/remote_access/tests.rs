use super::*;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

async fn start(model: Option<ModelSelection>, store: ChatStore) -> (Running, String, String) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let (scope, base) = (
        Scope {
            store,
            project_path: "remote-fixture-project".into(),
            project_name: "显式共享项目".into(),
            session_id: 1,
            public_origin: None,
            port,
            model,
        },
        format!("http://127.0.0.1:{port}"),
    );
    let (running, status) = Running::launch(Arc::new(socket), scope);
    let url = status.pairing_url.unwrap();
    (running, base, url.split('#').last().unwrap().to_string())
}

#[test]
fn optional_tunnel_requires_a_single_https_origin() {
    assert_eq!(
        public_origin(Some("https://Example.com:443/".into()))
            .unwrap()
            .as_deref(),
        Some("https://example.com")
    );
    for bad in [
        "http://example.com",
        "https://example.com/path",
        "https://name@example.com/",
        "https://example.com/#token",
    ] {
        assert!(public_origin(Some(bad.into())).is_err());
    }
}

#[tokio::test]
async fn browser_is_bound_to_one_session_and_revoked_on_rotation_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    store.shared_transcript(1).await.unwrap();
    // Share the original conversation while the desktop has another active one.
    store.run(|conn| {
        let body=json!({"turns":[{"user":"shared question","answer":"shared answer","mode":"local","evidence":[]}]});
        conn.execute("UPDATE desktop_chat_sessions SET snapshot=? WHERE id=1",[body.to_string()]).unwrap();
        conn.execute("INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'private',NULL)",[]).unwrap();
        let unrelated=json!({"turns":[{"user":"private question","answer":"private answer","mode":"local","evidence":[]}]});
        conn.execute("UPDATE conversation SET body=? WHERE id=1",[unrelated.to_string()]).unwrap();
        Ok(())
    }).await.unwrap();
    let (service, base, token) = start(None, store).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let history = format!("{base}/api/history");
    let response = client.get(&base).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(!response.text().await.unwrap().contains(&token));
    assert_eq!(
        client.get(&history).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(&history)
            .bearer_auth(&token)
            .header("Origin", "https://unrelated.example")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .get(&history)
            .bearer_auth(&token)
            .header("Host", "unrelated.example")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let result = client
        .get(&history)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        result["history"],
        json!([{"user":"shared question","answer":"shared answer"}])
    );
    assert_eq!(
        client
            .post(format!("{base}/api/ask"))
            .bearer_auth(&token)
            .json(&json!({"question":"hi"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let listener = service.listener.clone();
    let scope = service.scope.clone();
    service.close().await;
    let (next, paired) = Running::launch(listener, scope);
    assert!(!paired.pairing_url.unwrap().contains(&token));
    assert_eq!(
        client
            .get(&history)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    next.close().await;
    assert!(client.get(&history).send().await.is_err());
}

#[tokio::test]
async fn ask_uses_frozen_text_only_model_and_discussion_is_ephemeral() {
    use crate::models::{catalog::ModelProvider, picker::ModelPicker};
    use http_body_util::{BodyExt, Full};
    use hyper::{
        body::{Bytes, Incoming},
        Request, Response,
    };
    let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}/v1/", backend.local_addr().unwrap());
    let (started, received) = oneshot::channel();
    let witness = tokio::spawn(async move {
        let service = hyper::service::service_fn(|req: Request<Incoming>| async move {
            let body = req.into_body().collect().await.unwrap().to_bytes();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert!(request.get("tools").is_none());
            let text = &request["messages"][1]["content"].as_str().unwrap();
            assert!(text.contains("文献资料") && !text.contains("execution_trace"));
            let data = json!({"choices":[{
                "message":{"role":"assistant","content":"{\"answer\":\"从给定材料得到结论\"}"},
                "finish_reason":"stop"
            }]});
            Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from(
                data.to_string(),
            ))))
        });
        let (conn, _) = backend.accept().await.unwrap();
        hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(hyper_util::rt::TokioIo::new(conn), service)
            .await
            .unwrap();
        let (hold, _) = backend.accept().await.unwrap();
        let _ = started.send(());
        // A pending model response must not hold the bridge alive after revocation.
        let _held = hold;
        std::future::pending::<()>().await;
    });
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let model = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: ModelProvider::Custom,
                model: Some("remote-text".into()),
                base_url: Some(endpoint),
            },
        )
        .await
        .unwrap();
    let (service, base, token) = start(Some(model), store.clone()).await;
    let client = Client::builder().no_proxy().build().unwrap();
    let ask = || {
        client
            .post(format!("{base}/api/ask"))
            .bearer_auth(&token)
            .json(&json!({"question":"概括文献资料"}))
            .send()
    };
    let response = ask().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let answer = response.json::<Value>().await.unwrap();
    assert_eq!(answer["turn"]["answer"], "从给定材料得到结论");
    let history = client
        .get(format!("{base}/api/history"))
        .bearer_auth(token.clone())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(history["remote"][0], answer["turn"]);
    assert!(store
        .shared_transcript(1)
        .await
        .unwrap()
        .history()
        .is_empty());
    let pending = tokio::spawn(ask());
    tokio::time::timeout(Duration::from_secs(5), received)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), service.close())
        .await
        .unwrap();
    assert!(pending.await.unwrap().is_err());
    witness.abort();
}
