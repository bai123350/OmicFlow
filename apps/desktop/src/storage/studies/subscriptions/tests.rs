use super::*;

fn change() -> Change {
    Change::Create {
        kind: "doi".into(),
        term: "10.1234/Example".into(),
        interval_hours: 24,
    }
}

fn paper() -> Value {
    json!({"DOI":"10.1234/example","title":["Rainfall"],
        "update-to":[{"type":"retraction","DOI":"10.9999/other"}]})
}

#[tokio::test]
async fn reverse_lookup_only_matches_the_exact_corrected_work_without_refetching_known_notices() {
    let mut calls = Vec::new();
    let mut original = paper();
    let fallback = json!({"message":{"items":[
        {"DOI":"10.4321/unrelated","update-to":[{"type":"retraction","DOI":"10.1234/examples"}]},
        {"DOI":"10.4321/Notice","update-to":[
            {"type":"correction","DOI":"10.1234/Example"},
            {"type":"retraction","DOI":"10.1234/other"}
        ]}
    ]}});
    let row = fetch::resolve_work("10.1234/example", |url| {
        let response = if calls.is_empty() {
            json!({"message":original})
        } else {
            fallback.clone()
        };
        calls.push(url);
        std::future::ready(Ok(response))
    })
    .await
    .unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[1]
        .query_pairs()
        .any(|(k, v)| k == "filter" && v == "updates:10.1234/example"));
    assert_eq!(row.notices.len(), 1);
    assert_eq!(row.notices[0].kind, "correction");
    assert_eq!(row.notices[0].doi.as_deref(), Some("10.4321/notice"));
    original["updated-by"] = json!([{"type":"retraction","DOI":"10.4321/notice"}]);
    calls.clear();
    fetch::resolve_work("10.1234/example", |url| {
        calls.push(url);
        std::future::ready(Ok(json!({"message":original})))
    })
    .await
    .unwrap();
    assert_eq!(calls.len(), 1);
}

#[test]
fn restrict_input_and_match_the_exact_subject_not_the_notice() {
    assert!(valid("query", "daily rainfall"));
    assert!(!valid("query", r"C:\private\sample"));
    assert!(!valid("doi", "https://elsewhere.net/path"));
    assert!(!valid("pmid", "44?redirect"));
    assert!(!valid("pmid", "0"));
    let mut work = paper();
    assert!(crossref(&work, Some("10.1234/example"))
        .unwrap()
        .notices
        .is_empty());
    assert!(crossref(&work, Some("10.1234/wrong")).is_err());
    work["updated-by"] = json!([{"type":"correction","DOI":"10.9999/Erratum"}]);
    let corrected = crossref(&work, None).unwrap();
    assert_eq!(corrected.notices[0].kind, "correction");
    assert_eq!(corrected.notices[0].doi.as_deref(), Some("10.9999/erratum"));
    let alex = json!({"ids":{"pmid":"https://pubmed.ncbi.nlm.nih.gov/1234/"},"title":"Rainfall",
        "doi":"https://doi.org/10.1234/EXAMPLE","is_retracted":true});
    assert!(openalex(&alex, "123").is_err());
    let row = openalex(&alex, "1234").unwrap();
    assert_eq!(row.notices[0].kind, "retraction");
    assert_eq!(row.doi.as_deref(), Some("10.1234/example"));
    let url = fetch::crossref_url("doi", "10.1234/x?email=private#other").unwrap();
    assert_eq!(url.host_str(), Some("api.crossref.org"));
    assert!(url.query().is_none() && url.fragment().is_none());
    let query = fetch::crossref_url("query", "a&rows=100").unwrap();
    assert_eq!(
        query.query_pairs().find(|(k, _)| k == "rows").unwrap().1,
        "10"
    );
}

#[tokio::test]
async fn poll_preserves_baseline_on_error_and_only_flags_matching_archive_versions() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    store
        .run(|mut c| {
            let tx = c.transaction().map_err(db)?;
            ensure(&tx)?;
            manuscripts::ensure(&tx)?;
            let sections=["10.1234/other","10.1234/example","10.1234/Example"].map(|doi|json!({
                "heading":"Rainfall","text":"","displays":[],
                "citations":[{"label":doi,"url":if doi.ends_with("Example"){String::new()}else{format!("https://doi.org/{doi}")},"version":0,
                    "kind":"manual","digest":"","locator":""}]
            }));
            let draft: manuscripts::Draft =
                serde_json::from_value(json!({"title":"Rainfall","sections":sections})).unwrap();
            let encoded = draft.encode()?;
            tx.execute(
                "INSERT INTO desktop_manuscripts(project,revision,digest,body) VALUES('A',1,?1,?2)",
                params![manuscripts::hash(&encoded), encoded],
            )
            .map_err(db)?;
            let study = create(&tx, "A", 1, "Rainfall")?;
            for (origin, doi) in [("first", "10.1234/example"), ("another", "10.1234/other")] {
                append_to(
                    &tx,
                    study,
                    Observation {
                        project: "A",
                        session: 1,
                        kind: "literature",
                        origin,
                        title: "Rainfall",
                        legacy: false,
                    },
                    json!({"sources":[{"id":1,"urls":[format!("https://doi.org/{doi}")]}]}),
                )?;
            }
            modify(&tx, "A", 1, change())?;
            assert!(modify(&tx, "A", 1, change()).is_err());
            let sub = read_many(&tx, "A", 1)?.remove(0);
            assert_eq!(sub.term, "10.1234/example");
            let job = claim(&tx, None)?.unwrap();
            assert!(claim(&tx, None)?.is_none());
            let unchanged = crossref(&paper(), None)?;
            finish(&tx, &job, Ok(vec![unchanged.clone()]))?;
            assert!(claim(&tx, None)?.is_none());
            let manual =
                || claim(&tx, Some(("A", 1, sub.id.as_str())))?.ok_or_else(|| "no job".to_string());
            finish(&tx, &manual()?, Err("timeout".into()))?;
            assert_eq!(read_many(&tx, "A", 1)?[0].error.as_deref(), Some("timeout"));
            finish(&tx, &manual()?, Ok(vec![unchanged]))?;
            assert_eq!(read_many(&tx, "A", 1)?[0].updates.len(), 1);
            let mut work = paper();
            work["updated-by"] = json!([{"type":"retraction","DOI":"10.9999/notice"}]);
            finish(&tx, &manual()?, Ok(vec![crossref(&work, None)?]))?;
            let history = read_many(&tx, "A", 1)?.remove(0);
            assert!(history.error.is_none());
            assert_eq!(history.updates.len(), 2);
            assert_eq!(history.updates[0].kind, "retraction");
            assert_eq!(history.updates[0].impact.len(), 1);
            assert_eq!(history.updates[0].impact[0].study, study);
            assert_eq!(history.updates[0].revision, Some(1));
            assert_eq!(history.updates[0].sections, [2,3]);
            assert!(read_many(&tx, "B", 1)?.is_empty());
            // The warning follows exact identifiers in a different revision.
            // The old positions, a title match and the notice DOI do not count.
            let cites = ["10.1234/Example","10.9999/notice","Rainfall","10.1234/example2"].map(|label|json!({
                "label":label,"url":"","version":0,"kind":"manual","digest":"","locator":""
            }));
            let revised: manuscripts::Draft = serde_json::from_value(json!({
                "title":"Revised","sections":[{"heading":"New","text":"","displays":[],
                    "citations":cites}]
            })).unwrap();
            let notices = |p, session| publication_notices(&tx, p, session, &revised);
            assert_eq!(json!(notices("A", 1)?),json!({"10.1234/Example":["retraction"]}));
            assert!(notices("B", 1)?.is_empty());
            assert!(notices("A", 2)?.is_empty());
            finish(&tx, &manual()?, Err("network error".into()))?;
            assert_eq!(notices("A", 1)?.len(),1);
            finish(&tx, &manual()?, Ok(vec![crossref(&paper(), None)?]))?;
            assert!(notices("A", 1)?.is_empty());
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn pause_rejects_late_worker_and_delete_cascades() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    store
        .run(|mut c| {
            let tx = c.transaction().map_err(db)?;
            ensure(&tx)?;
            modify(&tx, "A", 1, change())?;
            let job = claim(&tx, None)?.unwrap();
            let id = job.id.clone();
            assert!(modify(&tx, "B", 1, Change::Delete { id: id.clone() }).is_err());
            modify(
                &tx,
                "A",
                1,
                Change::Pause {
                    id: id.clone(),
                    paused: true,
                },
            )?;
            finish(&tx, &job, Ok(vec![crossref(&paper(), None)?]))?;
            assert!(read_many(&tx, "A", 1)?[0].updates.is_empty());
            assert!(claim(&tx, None)?.is_none());
            modify(
                &tx,
                "A",
                1,
                Change::Pause {
                    id: id.clone(),
                    paused: false,
                },
            )?;
            let fresh = claim(&tx, None)?.unwrap();
            finish(&tx, &fresh, Ok(vec![crossref(&paper(), None)?]))?;
            modify(&tx, "A", 1, Change::Delete { id })?;
            assert!(read_many(&tx, "A", 1)?.is_empty());
            let count: i64 = tx
                .query_row("SELECT COUNT(*) FROM desktop_research_updates", [], |r| {
                    r.get(0)
                })
                .map_err(db)?;
            assert_eq!(count, 0);
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
}
