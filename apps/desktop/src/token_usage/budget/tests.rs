use super::*;
use crate::{
    models::catalog::ModelProvider,
    token_usage::{scope, Call, Origin},
};

async fn query(store: &ChatStore, path: &str, request: Request) -> Result<Value, String> {
    let path = path.to_owned();
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let result = update(&tx, &path, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await
}

fn call() -> impl Future<Output = Result<Option<Call>, String>> {
    Call::prepare(ModelProvider::Custom, "fixture", Some(31))
}

#[tokio::test]
async fn one_remaining_slot_cannot_go_to_two_connections_or_an_incomplete_group() {
    let root = tempfile::tempdir().unwrap();
    let a = ChatStore::new(root.path().into());
    let b = ChatStore::new(root.path().into());
    let project = root.path().to_str().unwrap();
    query(&a, project, Request::Set { limit: 1 }).await.unwrap();
    let denied = scope(
        &a,
        Some(project),
        Some(1),
        Origin::Desktop,
        group(2, async { panic!("group was polled") }),
    )
    .await;
    assert!(denied.is_err());
    let (left, right) = tokio::join!(
        scope(&a, Some(project), Some(1), Origin::Desktop, call()),
        scope(&b, Some(project), Some(2), Origin::Remote, call())
    );
    assert_ne!(left.is_ok(), right.is_ok());
    drop(left.or(right).unwrap().unwrap());
    let reopened = ChatStore::new(root.path().into());
    let alias = format!("{project}{}", std::path::MAIN_SEPARATOR);
    assert!(
        scope(&reopened, Some(&alias), Some(3), Origin::Desktop, call())
            .await
            .is_err()
    );
    let denied = scope(
        &reopened,
        Some(&alias),
        Some(3),
        Origin::Remote,
        group(2, async { panic!("alias bypassed cap") }),
    )
    .await;
    assert!(denied.is_err());
    assert!(
        scope(&reopened, Some(project), Some(3), Origin::Desktop, call())
            .await
            .is_err()
    );
    let view = query(&reopened, project, Request::Read).await.unwrap();
    assert_eq!(view["dispatched"], 1);
    assert_eq!(view["estimated"], 31);
    assert_eq!(view["reserved"], 0);
    assert!(view["input"].is_null());
    let other = root.path().join("other");
    let call = scope(&a, other.to_str(), Some(2), Origin::Remote, call())
        .await
        .unwrap()
        .unwrap();
    call.uncertain().await;
    assert_eq!(
        query(&b, other.to_str().unwrap(), Request::Read)
            .await
            .unwrap()["unconfirmed"],
        1
    );
}

#[tokio::test]
async fn group_slots_can_only_be_consumed_once_and_unsent_reservations_are_released() {
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let project = root.path().to_str().unwrap();
    query(&store, project, Request::Set { limit: 2 })
        .await
        .unwrap();
    scope(&store, Some(project), Some(1), Origin::Desktop, async {
        group(2, async {
            call()
                .await
                .unwrap()
                .unwrap()
                .record(br#"{"usage":{"prompt_tokens":4,"completion_tokens":6}}"#)
                .await;
            let view = query(&store, project, Request::Read).await.unwrap();
            assert_eq!(view["reserved"], 1);
            assert_eq!(view["sent"], 1);
            assert_eq!(view["input"], 4);
            assert_eq!(view["output"], 6);
            assert_eq!(view["estimated"], 31);
            assert_eq!(view["settled"], 1);
            let id = view["holds"][0]["id"].as_str().unwrap().to_owned();
            query(&store, project, Request::Release { reservation: id })
                .await
                .unwrap();
            assert!(call().await.is_err());
        })
        .await
        .unwrap();
        call().await.unwrap().unwrap().uncertain().await;
        assert!(call().await.is_err());
    })
    .await;
    let view = query(&store, project, Request::Read).await.unwrap();
    assert_eq!(view["reserved"], 0);
    assert_eq!(view["unconfirmed"], 1);
    assert_eq!(view["sent"], 2);
    query(&store, project, Request::Disable).await.unwrap();
    scope(
        &store,
        Some(project),
        Some(1),
        Origin::Desktop,
        group(4, async { call().await.unwrap() }),
    )
    .await
    .unwrap();
    let view = query(&store, project, Request::Read).await.unwrap();
    assert_eq!(view["reserved"], 0);
    assert_eq!(view["sent"], 3);
}
