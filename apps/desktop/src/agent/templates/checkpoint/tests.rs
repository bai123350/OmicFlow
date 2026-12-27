use super::*;

#[tokio::test]
async fn interrupted_intent_requires_manual_reconciliation_and_no_consent_keeps_no_answers() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let first = "00000000-0000-4000-8000-000000000011";
    let second = "00000000-0000-4000-8000-000000000012";
    let current = store.clone();
    let (handle, template) = store
        .run(move |c| {
            let template = super::super::find(&c, "evidence-review")?;
            let handle = Handle::begin(
                &c,
                &current,
                Some("A"),
                1,
                first,
                None,
                &template,
                &BTreeMap::new(),
                &ModelSelection::local(),
                "secret-material",
                "original-context",
            )?
            .unwrap();
            Ok((handle, template))
        })
        .await
        .unwrap();
    let step = &template.steps[0];
    let outputs = BTreeMap::new();
    handle.intent(&store, step, &outputs).await.unwrap();
    handle
        .finish(&store, step, &outputs, &Some(Err("模型请求超时".into())))
        .await
        .unwrap();
    let reopened = ChatStore::new(root.path().into());
    let current = reopened.clone();
    let retry = reopened
        .run(move |c| {
            let row = apply(&c, &current, "A", 1, Request::List)?["items"][0].clone();
            assert!(!row.to_string().contains("secret-material"));
            assert_eq!(row["steps"]["claims"]["status"], "unknown");
            let hash = row["digest"].as_str().unwrap();
            let template = super::super::find(&c, "evidence-review")?;
            let resume = |hash| {
                Handle::begin(
                    &c,
                    &current,
                    Some("A"),
                    1,
                    second,
                    Some((first, hash)),
                    &template,
                    &BTreeMap::new(),
                    &ModelSelection::local(),
                    "secret-material",
                    "original-context",
                )
            };
            assert!(resume(hash).is_err());
            assert!(apply(
                &c,
                &current,
                "B",
                1,
                Request::ConfirmFailed {
                    id: first.into(),
                    digest: hash.into(),
                    step: "claims".into()
                }
            )
            .is_err());
            let changed = apply(
                &c,
                &current,
                "A",
                1,
                Request::ConfirmFailed {
                    id: first.into(),
                    digest: hash.into(),
                    step: "claims".into(),
                },
            )?;
            assert!(resume(hash).is_err());
            Ok(resume(changed["items"][0]["digest"].as_str().unwrap())?.unwrap())
        })
        .await
        .unwrap();
    assert!(handle.intent(&store, step, &outputs).await.is_err());
    retry.intent(&reopened, step, &outputs).await.unwrap();
    retry
        .finish(&reopened, step, &outputs, &Some(Ok("secret-output".into())))
        .await
        .unwrap();
    reopened
        .run(|c| {
            let body: String = c
                .query_row("SELECT body FROM workflow_checkpoints", [], |r| r.get(0))
                .unwrap();
            assert!(body.contains("omitted") && !body.contains("secret"));
            Ok(())
        })
        .await
        .unwrap();
    reopened.clear_session(1).await.unwrap();
    assert!(retry.intent(&reopened, step, &outputs).await.is_err());
}
