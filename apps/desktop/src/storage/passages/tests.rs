use super::*;
fn setup() -> Connection {
    let conn = crate::storage::test_connection();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn
}
fn batch(text: &str) -> Batch {
    Batch {
        session: Some(1),
        project: "A".into(),
        origin: String::new(),
        items: vec![Material {
            number: 1,
            title: "Article".into(),
            address: "https://example.org".into(),
            level: "摘要".into(),
            text: text.into(),
        }],
    }
}
fn read(row: &Value) -> Request {
    Request::Read {
        id: row["id"].as_str().unwrap().into(),
        digest: row["digest"].as_str().unwrap().into(),
        offset: 1,
        count: 2,
    }
}
#[test]
fn separate_unidentified_results_preserve_unicode_ranges_and_grants() {
    let conn = setup();
    save(&conn, batch("before")).unwrap();
    apply(&conn, "A", 1, Request::Allow { days: 1 }).unwrap();
    save(&conn, batch("a中文z")).unwrap();
    save(&conn, batch("b🪴!c")).unwrap();
    let list = apply(&conn, "A", 1, Request::List).unwrap();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(!list.to_string().contains("中文"));
    for (item, expected) in items.iter().zip(["🪴!", "中文"]) {
        assert_eq!(apply(&conn, "A", 1, read(item)).unwrap()["text"], expected);
        assert!(apply(&conn, "B", 1, read(item)).is_err());
        assert!(apply(&conn, "A", 2, read(item)).is_err());
    }
    let info = apply(&conn, "A", 1, Request::List).unwrap();
    assert_eq!(info["items"][0]["reads"], 1);
    assert_eq!(info["items"][0]["offset"], 1);
    apply(&conn, "A", 1, Request::Revoke).unwrap();
    assert!(apply(&conn, "A", 1, read(&items[0])).is_err());
    let new = apply(&conn, "A", 1, Request::Allow { days: 1 }).unwrap();
    assert_eq!(new["items"], json!([]));
}
#[test]
fn invalid_expired_and_tampered_snapshots_are_unreadable() {
    let conn = setup();
    apply(&conn, "A", 1, Request::Allow { days: 7 }).unwrap();
    save(&conn, batch("abcdefg")).unwrap();
    let item = &apply(&conn, "A", 1, Request::List).unwrap()["items"][0];
    let mut request = read(item);
    if let Request::Read { count, .. } = &mut request {
        *count = 2001;
    }
    assert!(apply(&conn, "A", 1, request).is_err());
    conn.execute("UPDATE saved_passages SET body='forged'", [])
        .unwrap();
    assert!(apply(&conn, "A", 1, read(item)).is_err());
    conn.execute("UPDATE passage_grants SET expires=0", [])
        .unwrap();
    assert_eq!(apply(&conn, "A", 1, read(item)).unwrap_err(), MISSING);
    assert_eq!(
        apply(&conn, "A", 1, Request::List).unwrap()["items"],
        json!([])
    );
    clear(&conn, 1).unwrap();
}
