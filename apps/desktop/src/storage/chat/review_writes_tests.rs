use super::{ChatStore, Conversation, ReviewWrites};
use serde_json::json;

// The service builds each page and its final receipt from the same pre-turn snapshot.
fn receipt(base: &Conversation, answer: &str) -> Conversation {
    let mut chat = base.clone();
    chat.record_crossref_search("review", "crossref".into(), "query", answer.into(), vec![]);
    chat.remember_literature_cursor(None, "review", json!(answer));
    chat
}

#[tokio::test]
async fn a_late_page_cannot_replace_the_final_receipt_or_its_cursor() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let (revision, base) = store.load().await.unwrap();
    let writes = ReviewWrites::new(revision);
    writes
        .save(&store, receipt(&base, "page 1"), false)
        .await
        .unwrap();
    let late_page = writes.save(&store, receipt(&base, "page 2"), false);
    writes
        .save(&store, receipt(&base, "finished"), true)
        .await
        .unwrap();
    late_page.await.unwrap();

    let reopened = ChatStore::new(root.path().into());
    let (saved_revision, chat) = reopened.load().await.unwrap();
    assert_eq!(saved_revision, revision + 2);
    assert_eq!(chat.history().len(), 1);
    assert_eq!(chat.history()[0].answer, "finished");
    assert_eq!(chat.literature_cursor(None), Some(&json!("finished")));
}

#[tokio::test]
async fn clearing_a_saved_page_invalidates_its_pending_writes() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let (revision, base) = store.load().await.unwrap();
    let writes = ReviewWrites::new(revision);
    writes
        .save(&store, receipt(&base, "page 1"), false)
        .await
        .unwrap();
    let late_page = writes.save(&store, receipt(&base, "page 2"), false);
    let reopened = ChatStore::new(root.path().into());
    reopened.clear().await.unwrap();

    assert!(late_page.await.is_err());
    assert!(writes
        .save(&store, receipt(&base, "finished"), true)
        .await
        .is_err());
    let (saved_revision, chat) = reopened.load().await.unwrap();
    assert_eq!(saved_revision, revision + 2);
    assert!(chat.history().is_empty());
    assert!(chat.literature_cursor(None).is_none());
}

#[tokio::test]
async fn successive_pages_and_the_final_receipt_archive_a_displaced_turn_once() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let (revision, mut full) = store.load().await.unwrap();
    let mut questions = Vec::new();
    for i in 0..16 {
        questions.push(format!("earlier {i}"));
        full.record_job_report(&questions[i], format!("answer {i}"));
    }
    store.save(revision, full).await.unwrap();
    let (revision, base) = store.load().await.unwrap();
    let writes = ReviewWrites::new(revision);
    for (answer, final_receipt) in [("page 1", false), ("page 2", false), ("finished", true)] {
        writes
            .save(&store, receipt(&base, answer), final_receipt)
            .await
            .unwrap();
    }

    let reopened = ChatStore::new(root.path().into());
    assert_eq!(
        reopened.load().await.unwrap().1.history()[0].user,
        "earlier 1"
    );
    let transcript = reopened.transcript_for_export(1).await.unwrap();
    questions.push("query".into());
    let restored: Vec<_> = transcript.history().iter().map(|turn| &turn.user).collect();
    assert_eq!(restored, questions.iter().collect::<Vec<_>>());
    assert_eq!(transcript.history().last().unwrap().answer, "finished");
}
