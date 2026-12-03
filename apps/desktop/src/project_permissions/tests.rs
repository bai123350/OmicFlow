use super::*;

#[tokio::test]
async fn global_and_project_rules_apply_independently_and_survive_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let a = Some("project-a");
    let b = Some("project-b");
    let defaults = Rules {
        model: Some(false),
        acp: Some(false),
        powershell: Some(false),
        hooks: Some(false),
    };
    assert!(ensure(&store, a, Capability::PowerShell).await.is_ok());
    settings(&store, None, Some((0, defaults))).await.unwrap();
    for cap in [Capability::Model, Capability::Acp, Capability::PowerShell] {
        assert!(ensure(&store, a, cap).await.is_err());
    }
    let project = Rules {
        acp: Some(true),
        ..Rules::default()
    };
    settings(&store, a, Some((0, project))).await.unwrap();
    assert!(ensure(&store, a, Capability::Acp).await.is_ok());
    assert!(ensure(&store, a, Capability::Model).await.is_err());
    assert!(ensure(&store, b, Capability::Acp).await.is_err());
    assert!(settings(&store, a, Some((0, Rules::default())))
        .await
        .is_err());
    let resumed = ChatStore::new(dir.path().into());
    assert!(ensure(&resumed, a, Capability::Acp).await.is_ok());
    settings(&resumed, a, Some((1, Rules::default())))
        .await
        .unwrap();
    assert!(ensure(&resumed, a, Capability::Acp).await.is_err());
    settings(&resumed, None, Some((1, Rules::default())))
        .await
        .unwrap();
    assert!(ensure(&resumed, a, Capability::Model).await.is_ok());
}

#[tokio::test]
async fn model_permission_is_checked_at_request_time_before_transport() {
    use crate::models::{catalog::ModelProvider, ModelSelection};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let model = ModelSelection {
        provider: ModelProvider::Custom,
        model: Some("text-fixture".into()),
        base_url: Some(format!("http://{}/v1/", listener.local_addr().unwrap())),
    };
    scope(&store, Some("a"), async {
        ensure_scoped_model().await.unwrap();
        settings(
            &store,
            Some("a"),
            Some((
                0,
                Rules {
                    model: Some(false),
                    ..Default::default()
                },
            )),
        )
        .await
        .unwrap();
        let result =
            crate::models::run_text_task(&model, "hi", "fixture", serde_json::json!({}), || {
                panic!("dispatch should be blocked")
            })
            .await;
        assert!(result.unwrap_err().contains("执行权限"));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(40), listener.accept())
                .await
                .is_err()
        );
        assert!(ensure(&store, Some("b"), Capability::Model).await.is_ok());
    })
    .await;
}
