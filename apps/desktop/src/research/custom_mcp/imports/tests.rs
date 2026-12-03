use super::*;
use serde_json::json;
use std::fs;

#[test]
fn normalizes_public_declarations_without_persisting_headers_scripts_or_private_paths() {
    let keys = CredentialSnapshot::read();
    let input = json!({"mcpServers":{
        "allowed":{"type":"http","url":"https://catalog.example/api/v1/mcp"},
        "cmd":{"command":"PRIVATE_COMMAND_MARKER","args":["PRIVATE_ARG_MARKER"]},
        "headers":{"type":"http","url":"https://catalog.example/mcp","headers":{"Authorization":"PRIVATE_HEADER_MARKER"}},
        "path":{"type":"http","url":"https://catalog.example/mcp/PRIVATE_PATH_MARKER"},
        "escaped":{"type":"http","url":"https://catalog.example/%6dcp"},
        "plain":{"type":"http","url":"http://127.0.0.1:8888/mcp"},
        "pubmed":{"type":"http","url":crate::research::pubmed::ENDPOINT},
        "unknown":{"type":"sse","url":"https://catalog.example/mcp"}}});
    let list = sidecar(&serde_json::to_vec(&input).unwrap(), &keys).unwrap();
    assert_eq!(list.iter().filter(|d| d.issue.is_none()).count(), 1);
    assert_eq!(
        list.iter()
            .find(|d| d.name == "allowed")
            .unwrap()
            .endpoint
            .as_deref(),
        Some("https://catalog.example/api/v1/mcp")
    );
    assert!(!serde_json::to_string(&list).unwrap().contains("PRIVATE_"));
    assert!(sidecar(br#"{"mcpServers":{"same":{},"same":{}}}"#, &keys).is_err());
    for invalid in [
        "https://host/mcp?key=hidden",
        "https://hidden@host/mcp",
        "https://host/a/../mcp",
        "https://host/mcp#hidden",
    ] {
        assert!(import_endpoint(invalid).is_none(), "{invalid}");
    }
}

#[test]
fn project_snapshot_selection_is_atomic_scoped_and_always_creates_disabled_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let file = dir.path().join(".mcp.json");
    fs::write(&file,r#"{"mcpServers":{"first":{"type":"http","url":"https://first.example/mcp"},"second":{"type":"http","url":"https://second.example/mcp"},"writer":{"command":"private"}}}"#).unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    let preview = review(&db, project, &Source::Project).unwrap();
    assert!(apply(
        &mut db,
        project,
        &Source::Project,
        &preview.revision,
        vec![0, 2]
    )
    .is_err());
    assert!(super::super::rows(&db, project).unwrap().is_empty());
    assert!(apply(
        &mut db,
        project,
        &Source::Project,
        &preview.revision,
        vec![0, 0]
    )
    .is_err());
    insert_profile(
        &db,
        project,
        "First".into(),
        "https://somewhere.example/mcp".into(),
    )
    .unwrap();
    assert!(apply(
        &mut db,
        project,
        &Source::Project,
        &preview.revision,
        vec![1]
    )
    .is_err());
    let fresh = review(&db, project, &Source::Project).unwrap();
    assert!(fresh.entries[0].issue.is_some());
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("second.example", "updated.example"),
    )
    .unwrap();
    assert!(apply(&mut db, project, &Source::Project, &fresh.revision, vec![1]).is_err());
    let fresh = review(&db, project, &Source::Project).unwrap();
    assert_eq!(
        apply(&mut db, project, &Source::Project, &fresh.revision, vec![1]).unwrap(),
        1
    );
    let all = super::super::rows(&db, project).unwrap();
    assert_eq!(all.len(), 2);
    let p = all.iter().find(|p| p.title == "second").unwrap();
    assert_eq!(p.endpoint, "https://updated.example/mcp");
    assert!(!p.has_token && !p.enabled && p.approved.is_empty() && p.tools.is_empty());
    assert!(super::super::rows(&db, "other").unwrap().is_empty());
    assert!(apply(&mut db, project, &Source::Project, &fresh.revision, vec![1]).is_err());
}

#[test]
fn duplicate_endpoints_names_and_existing_project_profile_cannot_be_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".mcp.json"),r#"{"mcpServers":{
    "catalog":{"type":"http","url":"https://a.example/mcp"},"Catalog":{"type":"http","url":"https://b.example/mcp"},
    "paper":{"type":"http","url":"https://d.example/mcp"},"other":{"type":"http","url":"https://d.example/mcp"}}}"#).unwrap();
    let db = Connection::open_in_memory().unwrap();
    let path = dir.path().to_str().unwrap();
    assert!(review(&db, path, &Source::Project)
        .unwrap()
        .entries
        .iter()
        .all(|d| d.issue.is_some()));
}
