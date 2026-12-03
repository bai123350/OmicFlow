use super::*;

#[test]
fn imports_only_an_explicit_file_and_preserves_the_reviewed_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".wisp")).unwrap();
    std::fs::write(root.join("AGENTS.md"), "use SI units").unwrap();
    std::fs::write(root.join(".wisp/WISP.md"), "draft in French").unwrap();
    let preview = files::preview(root, Source::Agents).unwrap();
    assert_eq!(
        files::preview(root, Source::Wisp).unwrap(),
        "draft in French"
    );
    std::fs::write(root.join("AGENTS.md"), "changed after preview").unwrap();
    let mut conn = Connection::open_in_memory().unwrap();
    transaction(&mut conn, None, |tx, id| {
        assert_eq!(current(tx, "a").unwrap().0, 0);
        store_rules(tx, "a", 0, &preview, Source::Agents)?;
        assert_eq!(pin(tx, "a", id, false)?, "use SI units");
        assert_eq!(view(tx, "a", id)?.source, "agents");
        Ok(())
    })
    .unwrap();
    std::fs::write(root.join("AGENTS.md"), "a".repeat(MAX_BYTES + 1)).unwrap();
    assert!(files::preview(root, Source::Agents).is_err());
    assert!(files::preview(root, Source::Settings).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let other = tempfile::tempdir().unwrap();
        symlink(root.join("AGENTS.md"), other.path().join("AGENTS.md")).unwrap();
        symlink(root.join(".wisp"), other.path().join(".wisp")).unwrap();
        assert!(files::preview(other.path(), Source::Agents).is_err());
        assert!(files::preview(other.path(), Source::Wisp).is_err());
    }
}

async fn prepare(store: &ChatStore, project: &'static str, revision: i64, text: &'static str) {
    store
        .run(move |mut c| {
            transaction(&mut c, None, |tx, _| {
                store_rules(tx, project, revision, text, Source::Settings)
            })
        })
        .await
        .unwrap();
}

async fn active_text(
    store: &ChatStore,
    project: Option<&str>,
    session: Option<i64>,
) -> Result<Value, String> {
    scope(store, project, session, async {
        let mut context = json!({"material":"fixture"});
        attach(&mut context, &CredentialSnapshot::read())?;
        Ok(context["project_instructions"].clone())
    })
    .await
}

#[tokio::test]
async fn rules_are_pinned_per_project_and_session_and_survive_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    assert_eq!(
        active_text(&store, Some("a"), Some(1)).await.unwrap(),
        Value::Null
    );
    prepare(&store, "a", 0, "use SI").await;
    prepare(&store, "b", 0, "use cm").await;
    let resumed = ChatStore::new(dir.path().into());
    assert_eq!(
        active_text(&resumed, Some("a"), None).await.unwrap(),
        Value::Null
    );
    assert_eq!(
        active_text(&resumed, Some("b"), Some(1)).await.unwrap(),
        "use cm"
    );
    assert_eq!(
        active_text(&resumed, None, None).await.unwrap(),
        Value::Null
    );
    resumed
        .run(|mut c| {
            transaction(&mut c, Some(1), |tx, id| {
                assert!(store_rules(tx, "a", 0, "outdated edit", Source::Settings).is_err());
                assert_eq!(view(tx, "a", id)?.session_revision, Some(0));
                assert_eq!(pin(tx, "a", id, true)?, "use SI");
                let old = view(tx, "a", id)?;
                assert_eq!(old.session_revision, Some(1));
                tx.execute(
                    "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=1",
                    [],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO desktop_chat_sessions(id,title) VALUES(2,'new')",
                    [],
                )
                .unwrap();
                Ok(())
            })
        })
        .await
        .unwrap();
    prepare(&resumed, "a", 1, "use SI with uncertainty").await;
    assert_eq!(
        active_text(&resumed, Some("a"), Some(2)).await.unwrap(),
        "use SI with uncertainty"
    );
    assert!(active_text(&resumed, Some("a"), Some(1)).await.is_err());
    resumed
        .run(|mut c| {
            transaction(&mut c, Some(2), |tx, _| {
                assert_eq!(pin(tx, "a", 1, false)?, "use SI");
                store_rules(tx, "a", 2, "", Source::Settings)?;
                assert_eq!(pin(tx, "a", 2, true)?, "");
                assert_eq!(current(tx, "b").unwrap().1, "use cm");
                Ok(())
            })
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn approved_instructions_reach_a_model_as_user_context_only() {
    use crate::models::{catalog::ModelProvider, ModelSelection};
    use http_body_util::{BodyExt, Full};
    use hyper::{
        body::{Bytes, Incoming},
        Request, Response,
    };
    use tokio::net::TcpListener;
    let backend = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let selected = ModelSelection {
        provider: ModelProvider::Custom,
        model: Some("fixture-text".into()),
        base_url: Some(format!("http://{}/v1/", backend.local_addr().unwrap())),
    };
    let witness = tokio::spawn(async move {
        let (stream, _) = backend.accept().await.unwrap();
        let handler = hyper::service::service_fn(|req: Request<Incoming>| async {
            let bytes = req.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(!body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("preserve SI units"));
            let input: Value =
                serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(
                input["context"]["project_instructions"],
                "preserve SI units"
            );
            assert_eq!(input["question"], "describe results");
            assert!(body.get("tools").is_none());
            let json = json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"{\"answer\":\"ok\"}"}}]});
            Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from(
                json.to_string(),
            ))))
        });
        hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(hyper_util::rt::TokioIo::new(stream), handler)
            .await
            .unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    prepare(&store, "a", 0, "preserve SI units").await;
    let answer = scope(
        &store,
        Some("a"),
        None,
        models::run_text_task(
            &selected,
            "describe results",
            "research",
            json!({"evidence":"fixture"}),
            || {},
        ),
    )
    .await
    .unwrap();
    assert_eq!(answer, "ok");
    witness.await.unwrap();
}
