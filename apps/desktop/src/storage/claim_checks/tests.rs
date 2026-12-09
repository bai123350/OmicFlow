use super::*;
use serde_json::{json, Value};

const SOURCE: &str = "11111111-1111-1111-1111-111111111111";
const FIRST: &str = "22222222-2222-2222-2222-222222222222";
const SECOND: &str = "33333333-3333-3333-3333-333333333333";
const THIRD: &str = "44444444-4444-4444-4444-444444444444";
const CLAIM: &str = "The score increased [1].";
const ANOTHER: &str = "Precision improved [1].";
const URL: &str = "https://pubmed.ncbi.nlm.nih.gov/12345/";

fn turn(id: Option<&str>) -> Value {
    json!({
        "action":"research","user":"Compare the studies.","answer":format!("{CLAIM} {ANOTHER}"),
        "request_id":id,"mode":"model","evidence":[],"source_urls":[URL],
        "research_tool":{"label":"PubMed","status":"succeeded","source_evidence":{
            "project":"p","sources":[{"id":1,"title":"Baseline paper","level":"abstract","text":"At 30 days scores increased."}],
            "claims":[{"text":CLAIM,"evidence":[],"missing_source_ids":[1]},
                      {"text":ANOTHER,"evidence":[],"missing_source_ids":[1]}]
        }}
    })
}

fn target() -> ClaimKey {
    ClaimKey {
        project: "p".into(),
        session_id: 1,
        source_request_id: Some(SOURCE.into()),
        question: None,
        answer: None,
        claim_index: 0,
        claim_text: CLAIM.into(),
    }
}

async fn persist(store: &ChatStore, body: Value) {
    let (revision, _) = store.load().await.unwrap();
    store
        .save(revision, serde_json::from_value(body).unwrap())
        .await
        .unwrap();
}

fn result() -> CheckResult {
    serde_json::from_value(json!({
        "verdict":"unresolved","summary":"未找到可核对的摘要。",
        "queries":[{"provider":"PubMed","purpose":"neutral","query":"assessment","returned":0,"error":null}],"sources":[]
    })).unwrap()
}

fn lease(start: BeginCheck) -> String {
    match start {
        BeginCheck::Start { lease, .. } => lease,
        BeginCheck::Existing(_) => panic!("expected a new check"),
    }
}

#[tokio::test]
async fn concurrent_clicks_share_one_attempt_and_reopen_preserves_request_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    persist(&store, json!({"turns":[turn(Some(SOURCE))]})).await;
    store.run(|conn| {
        conn.execute(
            "INSERT INTO literature_summaries(session_id,project,receipt,title,markdown,evidence_package)
             VALUES(1,'p',?1,'Title','Original Markdown','Original HTML')",
            [format!("id:{SOURCE}")],
        ).map_err(db)?;
        Ok(())
    }).await.unwrap();
    let (version, original) = store.load().await.unwrap();
    let original = serde_json::to_value(original).unwrap();
    let (a, b) = tokio::join!(
        store.begin_claim_check(target(), FIRST.into()),
        store.begin_claim_check(target(), SECOND.into())
    );
    let (start, joined, canonical) = match (a.unwrap(), b.unwrap()) {
        (s @ BeginCheck::Start { .. }, BeginCheck::Existing(existing)) => (s, existing, FIRST),
        (BeginCheck::Existing(existing), s @ BeginCheck::Start { .. }) => (s, existing, SECOND),
        _ => panic!("two calls must start exactly one check"),
    };
    assert_eq!(
        (joined.request_id.as_str(), joined.status.as_str()),
        (canonical, "running")
    );
    let BeginCheck::Start {
        lease,
        claim,
        original_urls,
        original_sources,
    } = start
    else {
        unreachable!()
    };
    assert_eq!(claim.text, CLAIM);
    assert_eq!(original_urls, [URL]);
    assert_eq!(original_sources[0].title, "Baseline paper");
    store
        .finish_claim_check(target(), canonical.into(), lease, Ok(result()))
        .await
        .unwrap();
    let reopened = ChatStore::new(dir.path().into());
    for id in [FIRST, SECOND] {
        let BeginCheck::Existing(prior) = reopened
            .begin_claim_check(target(), id.into())
            .await
            .unwrap()
        else {
            panic!("retry must retain the completed check")
        };
        assert_eq!(prior.request_id, canonical);
        assert_eq!(prior.status, "completed");
        assert_eq!(
            serde_json::to_value(prior.result.unwrap()).unwrap(),
            serde_json::to_value(result()).unwrap()
        );
        let other = ClaimKey {
            claim_index: 1,
            claim_text: ANOTHER.into(),
            ..target()
        };
        assert!(reopened.begin_claim_check(other, id.into()).await.is_err());
    }
    assert_eq!(
        reopened.claim_check_history(target()).await.unwrap().len(),
        1
    );
    let (after_version, after) = reopened.load().await.unwrap();
    assert_eq!(after_version, version);
    assert_eq!(serde_json::to_value(after).unwrap(), original);
    let report = reopened.run(|conn| {
        conn.query_row(
            "SELECT markdown,evidence_package FROM literature_summaries WHERE session_id=1 AND receipt=?1",
            [format!("id:{SOURCE}")], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)),
        ).map_err(db)
    }).await.unwrap();
    assert_eq!(report, ("Original Markdown".into(), "Original HTML".into()));
}

#[tokio::test]
async fn interrupted_and_failed_checks_are_auditable_and_retry_with_fresh_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    persist(&store, json!({"turns":[turn(Some(SOURCE))]})).await;
    let (a, b) = tokio::join!(
        store.begin_claim_check(target(), FIRST.into()),
        store.begin_claim_check(target(), FIRST.into()),
    );
    let stale = match (a.unwrap(), b.unwrap()) {
        (s @ BeginCheck::Start { .. }, BeginCheck::Existing(_))
        | (BeginCheck::Existing(_), s @ BeginCheck::Start { .. }) => lease(s),
        _ => panic!("only one worker can own the token"),
    };
    store
        .run(|conn| {
            conn.execute("UPDATE claim_checks SET expires=unixepoch()-1", [])
                .map(|_| ())
                .map_err(db)
        })
        .await
        .unwrap();
    let reopened = ChatStore::new(dir.path().into());
    let BeginCheck::Existing(interrupted) = reopened
        .begin_claim_check(target(), FIRST.into())
        .await
        .unwrap()
    else {
        panic!("same token may not repeat work")
    };
    assert_eq!(interrupted.error.as_deref(), Some(INTERRUPTED));
    let retry = lease(
        reopened
            .begin_claim_check(target(), SECOND.into())
            .await
            .unwrap(),
    );
    assert!(reopened
        .finish_claim_check(target(), FIRST.into(), stale, Ok(result()))
        .await
        .is_err());
    reopened
        .finish_claim_check(
            target(),
            SECOND.into(),
            retry,
            Err("Source unavailable".into()),
        )
        .await
        .unwrap();
    let history = reopened.claim_check_history(target()).await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|r| r.request_id.as_str())
            .collect::<Vec<_>>(),
        [SECOND, FIRST]
    );
    assert!(history
        .iter()
        .all(|r| r.status == "failed" && r.result.is_none()));
    assert_eq!(history[0].error.as_deref(), Some("Source unavailable"));
    assert!(matches!(
        reopened
            .begin_claim_check(target(), THIRD.into())
            .await
            .unwrap(),
        BeginCheck::Start { .. }
    ));
}

#[tokio::test]
async fn old_session_can_finish_and_clear_invalidates_only_its_own_checks() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    persist(&store, json!({"turns":[turn(Some(SOURCE))]})).await;
    let old = lease(
        store
            .begin_claim_check(target(), FIRST.into())
            .await
            .unwrap(),
    );
    store.run(|conn| conn.execute_batch(
        "UPDATE desktop_chat_sessions SET snapshot=(SELECT body FROM conversation WHERE id=1) WHERE id=1;
         INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'',NULL);"
    ).map_err(db)).await.unwrap();
    let current = ClaimKey {
        session_id: 2,
        ..target()
    };
    let pending = lease(
        store
            .begin_claim_check(current.clone(), SECOND.into())
            .await
            .unwrap(),
    );
    assert!(store.claim_check_history(target()).await.is_err());
    assert!(store
        .claim_check_history(current.clone())
        .await
        .unwrap()
        .iter()
        .all(|r| r.request_id == SECOND));
    assert!(store
        .finish_claim_check(current.clone(), FIRST.into(), old.clone(), Ok(result()))
        .await
        .is_err());
    store.clear().await.unwrap();
    assert!(store
        .finish_claim_check(current, SECOND.into(), pending, Ok(result()))
        .await
        .is_err());
    let saved = store
        .finish_claim_check(target(), FIRST.into(), old, Ok(result()))
        .await
        .unwrap();
    assert_eq!(saved.status, "completed");
    let counts = store
        .run(|conn| {
            conn.query_row(
        "SELECT (SELECT COUNT(*) FROM claim_checks),(SELECT COUNT(*) FROM claim_check_requests)",
        [], |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))
    ).map_err(db)
        })
        .await
        .unwrap();
    assert_eq!(counts, (1, 1));
}

#[tokio::test]
async fn only_exact_unique_original_claims_in_the_selected_project_can_run() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let modern = turn(Some(SOURCE));
    let legacy = turn(None);
    let old_key = ClaimKey {
        source_request_id: None,
        question: Some(legacy["user"].as_str().unwrap().into()),
        answer: Some(legacy["answer"].as_str().unwrap().into()),
        ..target()
    };
    persist(&store, json!({"turns":[modern]})).await;
    for invalid in [
        old_key.clone(),
        ClaimKey {
            project: "other".into(),
            ..target()
        },
        ClaimKey {
            claim_index: 1,
            ..target()
        },
        ClaimKey {
            claim_text: "The opposite".into(),
            ..target()
        },
        ClaimKey {
            source_request_id: Some("malformed".into()),
            ..old_key.clone()
        },
    ] {
        assert!(store
            .begin_claim_check(invalid, FIRST.into())
            .await
            .is_err());
    }
    let mut replay = modern.clone();
    replay["mode"] = json!("replay");
    persist(&store, json!({"turns":[replay]})).await;
    assert!(store.claim_check_history(target()).await.is_err());
    persist(
        &store,
        json!({"turns":[modern],"review_bindings":{(SOURCE):"[\"automatic-research\",\"other\"]"}}),
    )
    .await;
    assert!(store.claim_check_history(target()).await.is_err());
    persist(&store, json!({"turns":[legacy.clone(),legacy.clone()]})).await;
    assert!(store
        .begin_claim_check(old_key.clone(), FIRST.into())
        .await
        .is_err());
    persist(&store, json!({"turns":[legacy,modern]})).await;
    assert!(matches!(
        store
            .begin_claim_check(old_key, FIRST.into())
            .await
            .unwrap(),
        BeginCheck::Start { .. }
    ));
}
