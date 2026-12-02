use super::ChatStore;
use kagent_core::{agent::research::MAX_PAPER_MATERIAL_BYTES, chat::Conversation};
use serde_json::{json, Value};

const PROJECT: &str = "melanoma";
const PMID_URL: &str = "https://pubmed.ncbi.nlm.nih.gov/104/";
const READ_ID: &str = "00000000-0000-4000-8000-000000000104";
const BIB_ID: &str = "00000000-0000-4000-8000-000000000101";

fn direct_receipt() -> Conversation {
    let mut chat = Conversation::default();
    let abstract_text = format!("开头记录。{}已保存的结尾。", "随访结果。".repeat(2000));
    chat.record_pubmed_result(
        Some((READ_ID, json!(["pubmed", PROJECT]).to_string())),
        "请读取 PMID 104 的摘要",
        format!(
            "PubMed 文献摘要\n文章题名\nPMID 104 · {PMID_URL}\n期刊 研究期刊\n\n{abstract_text}"
        ),
        vec![PMID_URL.into()],
        None,
    );
    chat
}

#[tokio::test]
async fn legacy_pubmed_receipt_restores_only_bound_source_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let old = ChatStore::new(dir.path().to_owned());
    let chat = direct_receipt();
    assert!(serde_json::to_value(&chat)
        .unwrap()
        .get("paper_source")
        .is_none());
    let revision = old.load().await.unwrap().0;
    old.save(revision, chat).await.unwrap();
    drop(old);

    let reopened = ChatStore::new(dir.path().to_owned());
    let (revision, mut restored) = reopened.load().await.unwrap();
    let material = restored
        .paper_source(Some(PROJECT))
        .expect("old bound PubMed receipt");
    assert!(material.starts_with(&format!(
        "PubMed 文献摘要\n文章题名\nPMID 104 · {PMID_URL}\n期刊 研究期刊\n\n开头记录。"
    )));
    assert!(material.ends_with("已保存的结尾。"));
    assert!(material.len() <= MAX_PAPER_MATERIAL_BYTES);
    assert_eq!(
        material
            .matches(crate::research::pubmed::ABSTRACT_GAP)
            .count(),
        1
    );
    let (_, abstract_start) = restored.pubmed_paper_source(Some(PROJECT)).unwrap();
    assert!(material[abstract_start..].starts_with("开头记录。"));
    assert!(restored.paper_source(None).is_none());
    assert!(restored.paper_source(Some("another-project")).is_none());
    restored.record_memory("另一项任务", "新任务回执".into());
    reopened.save(revision, restored).await.unwrap();
    assert!(reopened
        .load()
        .await
        .unwrap()
        .1
        .paper_source(Some(PROJECT))
        .is_none());
}

#[test]
fn legacy_numbered_receipt_requires_its_original_project_and_bibliography() {
    let mut original = serde_json::to_value(direct_receipt()).unwrap();
    let mut read = original["turns"][0].clone();
    read["user"] = json!("读第 4 篇的摘要");
    read["answer"] = json!(read["answer"].as_str().unwrap().replacen(
        "PubMed 文献摘要",
        "PubMed 文献摘要 · 来源 [4]",
        1
    ));
    read["research_tool"] = json!({
        "label": "PubMed MCP · 读取摘要",
        "status": "succeeded",
        "pubmed_read": {"bibliography_request_id":BIB_ID, "source_id":4, "pmid":"104"}
    });
    let bibliography = json!({
        "user": "查文献", "answer": "检索结果", "mode": "local", "action": "research",
        "evidence": [], "request_id": BIB_ID,
        "research_tool": {
            "label": "PubMed MCP", "status": "succeeded",
            "pubmed_bibliography": {"project":PROJECT, "sources":[{"id":4, "pmid":"104"}]}
        }
    });
    original["turns"] = json!([bibliography, read]);
    original["review_bindings"][READ_ID] =
        json!(json!(["pubmed_abstract", PROJECT, BIB_ID, 4]).to_string());
    let restored = |body| {
        let mut chat: Conversation = serde_json::from_value(body).unwrap();
        super::legacy_pubmed::restore_paper_source(&mut chat);
        chat
    };
    let chat = restored(original.clone());
    let (material, start) = chat.pubmed_paper_source(Some(PROJECT)).unwrap();
    assert!(material.contains("来源 [4]") && material.contains("PMID 104"));
    assert!(material[start..].starts_with("开头记录。") && material.ends_with("已保存的结尾。"));
    let binding_path = format!("/review_bindings/{READ_ID}");
    for (path, invalid) in [
        (
            "/turns/0/research_tool/pubmed_bibliography/project",
            json!("another-project"),
        ),
        (
            "/turns/0/research_tool/pubmed_bibliography/sources/0/pmid",
            json!("105"),
        ),
        ("/turns/1/research_tool/pubmed_read/pmid", json!("105")),
        ("/turns/1/research_tool/status", json!("no_results")),
        (
            binding_path.as_str(),
            json!(json!(["pubmed_abstract", PROJECT, "other-bibliography", 4]).to_string()),
        ),
    ] {
        let mut body = original.clone();
        *body.pointer_mut(path).unwrap() = invalid;
        assert!(
            restored(body).paper_source(Some(PROJECT)).is_none(),
            "{path}"
        );
    }
}

#[tokio::test]
async fn legacy_pubmed_receipt_rejects_unbound_or_disagreeing_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().to_owned());
    let old = serde_json::to_value(direct_receipt()).unwrap();
    let binding_path = format!("/review_bindings/{READ_ID}");
    for (path, invalid) in [
        (binding_path.as_str(), json!("[\"pubmed\"]")),
        ("/turns/0/request_id", Value::Null),
        (
            "/turns/0/source_urls/0",
            json!("https://pubmed.ncbi.nlm.nih.gov/105/"),
        ),
        (
            "/turns/0/source_urls",
            json!([PMID_URL, "https://pubmed.ncbi.nlm.nih.gov/105/"]),
        ),
        ("/turns/0/user", json!("PubMed摘要：102")),
        ("/turns/0/user", json!("PubMed检索：melanoma")),
        ("/turns/0/mode", json!("model")),
        (
            "/turns/0/answer",
            json!(format!(
                "PubMed 文献摘要\n题名\nPMID 104 · {PMID_URL}\n\nPubMed 未收录该文献的摘要。"
            )),
        ),
    ] {
        let mut body = old.clone();
        *body.pointer_mut(path).unwrap() = invalid;
        let revision = store.load().await.unwrap().0;
        store
            .save(revision, serde_json::from_value(body).unwrap())
            .await
            .unwrap();
        let restored = store.load().await.unwrap().1;
        assert!(restored.paper_source(Some(PROJECT)).is_none(), "{path}");
        assert!(restored.paper_source(None).is_none(), "{path}");
    }
}

#[test]
fn legacy_short_cache_gains_provenance_only_for_an_exact_scoped_match() {
    let mut original = serde_json::to_value(direct_receipt()).unwrap();
    let answer = format!("PubMed 文献摘要\nTitle\nPMID 104 · {PMID_URL}\n\nObserved \"endpoint\".");
    original["turns"][0]["answer"] = json!(answer);
    for (project, cached, matches) in [
        (Some(PROJECT), answer.as_str(), true),
        (Some(PROJECT), "different abstract", false),
        (Some("another-project"), answer.as_str(), false),
    ] {
        let mut chat: Conversation = serde_json::from_value(original.clone()).unwrap();
        chat.remember_paper_source(project, cached.into());
        super::legacy_pubmed::restore_paper_source(&mut chat);
        assert_eq!(chat.paper_source(project), Some(cached));
        assert_eq!(chat.pubmed_paper_source(Some(PROJECT)).is_some(), matches);
    }
    original["review_bindings"][READ_ID] = json!(json!(["pubmed", null]).to_string());
    let mut chat: Conversation = serde_json::from_value(original).unwrap();
    super::legacy_pubmed::restore_paper_source(&mut chat);
    assert_eq!(chat.paper_source(None), Some(answer.as_str()));
    assert!(chat.paper_source(Some(PROJECT)).is_none());
}
