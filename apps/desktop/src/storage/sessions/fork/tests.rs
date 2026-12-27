use super::*;
use crate::storage::studies;

fn preview(reference: bool, findings: bool) -> Request {
    Request::Preview {
        ordinal: 1,
        reference,
        findings,
    }
}

fn create(preview: &Value) -> Request {
    Request::Create {
        ordinal: 1,
        reference: true,
        findings: true,
        digest: preview["digest"].as_str().unwrap().to_owned(),
        creation: "00000000-0000-4000-8000-000000000013".into(),
    }
}

async fn setup(store: &ChatStore) {
    let (rev, mut chat) = store.load().await.unwrap();
    chat.record_hypothesis_plan("hypothesis-private-id", "原始研究材料", "原始回答".into())
        .unwrap();
    chat.remember_paper_source(Some("A"), "待外发材料".into());
    chat.record_research_plan("parent-job", "随后启动的作业", "已发出".into());
    chat.remember_project_plan("A", "parent-job");
    // Evict the selected turn from the working tail.
    for _ in 0..18 {
        chat.record_memory("以后材料", "不属于摘要".into());
    }
    store.save(rev, chat).await.unwrap();
    store.run(|c|{
        c.execute_batch("INSERT INTO desktop_studies(id,project,title) VALUES(1,'A','父课题');
        INSERT INTO desktop_study_selection(project,session,study) VALUES('A',0,1);
        INSERT INTO workspace_research_tasks(task_id,session_id,project,kind) VALUES('parent-job',1,'A','plan');").unwrap();
        let origin="hypothesis-private-id";
        let body=json!({"project":"A","session_id":1,"plan_id":origin,"explanations":[{"explanation":"可能存在仪器偏差"},{"explanation":"file:///sensitive"}]}).to_string();
        let digest=hash((1,"A",1,"hypothesis",origin,&body));
        c.execute("INSERT INTO desktop_study_versions(project,study,session,kind,origin,digest,body) VALUES('A',1,1,'hypothesis',?1,?2,?3)",
            params![origin,digest,body]).unwrap();
        Ok(())
    }).await.unwrap();
}

#[tokio::test]
async fn archived_hypothesis_forks_to_a_non_executable_summary_without_task_access() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    setup(&store).await;
    let id = store
        .run(|c| {
            let safe = apply(&c, "A", 1, preview(false, false))?;
            assert!(safe["summary"].as_str().unwrap().contains("2 项候选解释"));
            assert!(!safe.to_string().contains("偏差") && !safe.to_string().contains("原课题"));
            let other = apply(&c, "B", 1, preview(true, true))?;
            assert!(!other.to_string().contains("解释"));
            let detailed = apply(&c, "A", 1, preview(true, true))?;
            assert!(
                detailed.to_string().contains("偏差") && detailed.to_string().contains("原课题 #1")
            );
            assert!(apply(&c, "B", 1, create(&detailed)).is_err());
            let result = apply(&c, "A", 1, create(&detailed))?;
            assert_eq!(apply(&c, "A", 1, create(&detailed))?, result);
            let id = result["id"].as_i64().unwrap();
            assert!(studies::selected(&c, "A", id, false)?.is_none());
            assert_eq!(active_session(&c, None)?, 1);
            Ok(id)
        })
        .await
        .unwrap();
    store.select(Some(id), 1).await.unwrap();
    // An explicit parent id or a stale task panel must not bypass the empty task cursor.
    let denied = |error: String| assert!(error.contains("请切回原会话"), "{error}");
    denied(
        store
            .research_snapshot("parent-job".into())
            .await
            .err()
            .unwrap(),
    );
    denied(
        store
            .decision_select_model(
                "parent-job".into(),
                1,
                crate::models::ModelSelection::local(),
            )
            .await
            .unwrap_err(),
    );
    denied(
        store
            .decision_answer("parent-job".into(), 1, "answer".into())
            .await
            .unwrap_err(),
    );
    denied(
        store
            .decision_answer_chat(
                "parent-job".into(),
                1,
                "answer".into(),
                "question".into(),
                "stale".into(),
            )
            .await
            .unwrap_err(),
    );
    let child = store.load().await.unwrap().1;
    assert_eq!(child.history().len(), 1);
    assert!(child.latest_task().is_none() && child.project_plan("A").is_none());
    assert!(child.paper_source(Some("A")).is_none() && child.recent_dialogue(3).is_empty());
    let serialized = serde_json::to_string(&child).unwrap();
    for text in [
        "parent-job",
        "随后",
        "外发材料",
        "原始",
        "以后材料",
        "sensitive",
        "hypothesis-private-id",
    ] {
        assert!(!serialized.contains(text), "{text}");
    }
    store
        .run(|c| {
            assert!(check_control(&c, "parent-job").is_err());
            assert!(apply(&c, "A", 1, preview(true, true)).is_err());
            c.execute(
                "INSERT INTO workspace_research_tasks(task_id,session_id,project,kind)
                SELECT 'child-job',id,'A','plan' FROM desktop_chat_sessions WHERE snapshot IS NULL",
                [],
            )
            .unwrap();
            check_control(&c, "child-job")?;
            Ok(())
        })
        .await
        .unwrap();
    store.select(Some(1), id).await.unwrap();
    let parent = store.active_transcript(Some(1)).await.unwrap();
    assert_eq!(parent.history().len(), 20);
    assert_eq!(parent.project_plan("A"), Some("parent-job"));
    store
        .run(|c| check_control(&c, "parent-job"))
        .await
        .unwrap();
}

#[tokio::test]
async fn broken_prefix_keeps_original_ordinals_and_only_available_tail() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    setup(&store).await;
    store.run(|c|{
        c.execute("UPDATE desktop_chat_archive SET turn='{}' WHERE id=(SELECT min(id) FROM desktop_chat_archive)",[]).unwrap();
        let list=apply(&c,"A",1,Request::List)?;
        assert_eq!(list["points"][0]["ordinal"],20);
        assert_eq!(list["points"].as_array().unwrap().len(),16);
        assert!(list["effects"].as_str().unwrap().contains("1 条任务登记"));
        assert!(apply(&c,"A",1,preview(false,false)).is_err());
        let draft=apply(&c,"A",1,Request::Preview{ordinal:5,reference:true,findings:true})?;
        assert!(draft["summary"].as_str().unwrap().contains("第 5 轮"));
        assert!(!draft.to_string().contains("仪器偏差"));
        Ok(())
    }).await.unwrap();
}

#[tokio::test]
async fn changed_or_deleted_sources_invalidate_preview_and_fall_back_to_provenance() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    setup(&store).await;
    store
        .run(|c| {
            let before = apply(&c, "A", 1, preview(true, true))?;
            c.execute("UPDATE desktop_study_versions SET body='{}'", [])
                .unwrap();
            assert!(apply(&c, "A", 1, create(&before)).is_err());
            c.execute("DELETE FROM desktop_studies WHERE id=1", [])
                .unwrap();
            let now = apply(&c, "A", 1, preview(true, true))?;
            assert!(!now.to_string().contains("偏差"));
            assert!(now.to_string().contains("来源摘要"));
            assert!(apply(
                &c,
                "A",
                1,
                Request::Preview {
                    ordinal: 21,
                    reference: true,
                    findings: false
                }
            )
            .is_err());
            Ok(())
        })
        .await
        .unwrap();
}
