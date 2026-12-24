use super::*;
use kagent_core::agent::research_loop::{DatabaseSearch, SearchKind};
use serde_json::{json, Value};

const PROJECT: &str = "project A";
const ID: &str = "12345678-1234-4123-8123-123456789000";
const DOI: &str = "https://doi.org/10.1234/fixture";
const PUBMED: &str = "https://pubmed.ncbi.nlm.nih.gov/12345/";

fn history(turn: &ChatTurn, chat: &Conversation, project: Option<&str>) -> Value {
    json!(ChatReceipt::from_history(turn, chat, project))
}

#[tokio::test]
async fn single_search_is_project_scoped_in_immediate_and_reopened_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let mut search = DatabaseSearch::planned("crossref", "Crossref", SearchKind::Topic);
    search.begin_batch(1, "private query", Some("from 2020".into()));
    let turn = chat.record_crossref_result(
        ID,
        json!(["crossref", PROJECT]).to_string(),
        "检索",
        format!("Crossref 书目检索 · 1 条结果\n\n1. Study A\nDOI：{DOI}"),
        vec![DOI.into()],
        search,
    );
    store.save(revision, chat).await.unwrap();
    let sent = json!(ChatReceipt::sent(turn.clone(), &store, Some(PROJECT)).await);
    let chat = store.active_transcript(Some(1)).await.unwrap();
    let saved = chat.history().last().unwrap();
    let reopened = history(saved, &chat, Some(PROJECT));
    assert_eq!(reopened, sent);
    assert!(reopened.get("summary_out_of_scope").is_none());
    assert_eq!(
        sent["desk_literature"],
        json!({
            "project":PROJECT,"sources":[{"id":1,"title":"Study A","level":"bibliography","urls":[DOI]}]
        })
    );
    assert_eq!(
        sent["research_tool"]["database_searches"][0]["batches"][0]["query"],
        "private query"
    );
    for receipt in [
        history(saved, &chat, None),
        history(saved, &chat, Some("project B")),
        json!(ChatReceipt::sent(turn, &store, Some("project B")).await),
    ] {
        assert!(receipt.get("desk_literature").is_none());
        assert_eq!(receipt["summary_out_of_scope"], true);
        let row = &receipt["research_tool"]["database_searches"][0];
        assert!(row.get("batches").is_none());
        assert_eq!(row["pages_read"], 1);
    }
}

#[test]
fn desk_literature_requires_verified_sources_and_matching_bindings() {
    let base = json!(["automatic-research", PROJECT, {}, null]).to_string();
    for binding in [
        base.clone(),
        json!([base, "continue_from", "prior"]).to_string(),
    ] {
        let mut chat = Conversation::default();
        let mut turn = chat.record_pubmed_result(
            Some((ID, binding)),
            "综述",
            format!("材料 [1]\n\n来源\n\n[1] Study B · 摘要\nPMID 12345 · {PUBMED}"),
            vec![PUBMED.into()],
            Some(serde_json::from_value(json!({"label":"PubMed","status":"succeeded"})).unwrap()),
        );
        assert_eq!(
            history(&turn, &chat, Some(PROJECT))["desk_literature"],
            json!({
                "project":PROJECT,"sources":[{"id":1,"title":"Study B","level":"abstract","urls":[PUBMED]}]
            })
        );
        assert!(history(&turn, &Conversation::default(), Some(PROJECT))
            .get("desk_literature")
            .is_none());
        turn.source_urls.clear();
        assert!(history(&turn, &chat, Some(PROJECT))
            .get("desk_literature")
            .is_none());
    }
}

#[test]
fn old_pubmed_bibliography_uses_its_saved_project_only_when_no_binding_exists() {
    let mut chat = Conversation::default();
    let turn = chat.record_pubmed_result(
        Some((ID, "invalid".into())),
        "PubMed",
        format!("PubMed 文献检索 · 1 条\n\n1. Study C\nPMID 12345 · {PUBMED}"),
        vec![PUBMED.into()],
        Some(
            serde_json::from_value(json!({"label":"PubMed","status":"succeeded",
                "pubmed_bibliography":{"project":PROJECT,"sources":[{"id":1,"pmid":"12345"}]}
            }))
            .unwrap(),
        ),
    );
    assert!(history(&turn, &chat, Some(PROJECT))
        .get("desk_literature")
        .is_none());
    let legacy = Conversation::default();
    assert_eq!(
        history(&turn, &legacy, Some(PROJECT))["desk_literature"]["sources"][0]["title"],
        "Study C"
    );
    assert!(history(&turn, &legacy, Some("project B"))
        .get("desk_literature")
        .is_none());
}

#[test]
fn assignments_are_only_exposed_in_their_originating_project() {
    let chat = Conversation::default();
    let turn: ChatTurn = serde_json::from_value(json!({
        "action":"research","mode":"model","evidence":[],"user":"review","answer":"report",
        "execution_trace":{"elapsed_ms":9,"steps":[
            {"id":1,"label":"model","state":"succeeded","output":"done",
             "dispatch":{"project":PROJECT,"instructions":"internal task","reply":"internal result"}}
        ]}
    })).unwrap();
    for project in [None, Some("project B")] {
        let projected = history(&turn, &chat, project);
        let step = &projected["execution_trace"]["steps"][0];
        assert!(step.get("dispatch").is_none());
        assert_eq!(step["state"], "succeeded");
    }
    assert_eq!(
        history(&turn, &chat, Some(PROJECT))["execution_trace"]["steps"][0]["dispatch"]["reply"],
        "internal result"
    );
}
