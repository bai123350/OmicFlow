use super::*;
use std::io::{Cursor, Write};

const SKILL:&str="---\nname: audit-trail\ndescription: Summarize provenance for a research claim.\n---\nRecord provenance, assumptions and evidence.";
const MANIFEST: &str = r#"{"schema":"wisp.plugin.v1","id":"research-methods","display_name":"Research methods","version":"1.0.0","skills":["skills/audit-trail"]}"#;

fn zipped(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for &(path, text) in entries {
        archive
            .start_file(
                path,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        archive.write_all(text.as_bytes()).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

#[test]
fn imports_only_declared_skill_text_from_native_manifest_and_one_file_archives() {
    let bytes = zipped(&[
        ("root/.wisp-plugin/plugin.json", MANIFEST),
        ("root/skills/audit-trail/SKILL.md", SKILL),
        ("root/other.bin", "unneeded data"),
    ]);
    let package = archive::parse("methods.zip", &bytes).unwrap();
    assert_eq!(package.key, "plugin:research-methods");
    assert_eq!(package.skills.len(), 1);
    assert_eq!(package.version, "1.0.0");
    assert_eq!(
        package.skills[0].body,
        "Record provenance, assumptions and evidence."
    );
    assert_eq!(
        archive::parse("one.zip", &zipped(&[("audit-trail/SKILL.md", SKILL)]))
            .unwrap()
            .key,
        "skill:audit-trail"
    );
}

#[test]
fn rejects_unsafe_or_unavailable_package_features_before_storage() {
    let with_mcp = MANIFEST.replace("\"skills\":", "\"mcp_servers\":[{}],\"skills\":");
    for entries in [
        vec![("../SKILL.md", SKILL)],
        vec![("one/SKILL.md", SKILL), ("two/SKILL.md", SKILL)],
        vec![(".wisp-plugin/plugin.json", MANIFEST)],
        vec![
            (".wisp-plugin/plugin.json", &with_mcp),
            ("skills/audit-trail/SKILL.md", SKILL),
        ],
        vec![(".mcp.json", "{}"), ("SKILL.md", SKILL)],
    ] {
        assert!(archive::parse("invalid.zip", &zipped(&entries)).is_err());
    }
    let large = "a".repeat(40 * 1024);
    assert!(archive::parse("large.zip", &zipped(&[("SKILL.md", &large)])).is_err());
}

#[tokio::test]
async fn activation_is_scoped_rechecked_and_survives_restart_and_replacement() {
    let folder = tempfile::tempdir().unwrap();
    let store = ChatStore::new(folder.path().into());
    let package = archive::parse("SKILL.md", SKILL.as_bytes()).unwrap();
    let key = package.key.clone();
    let digest = package.sha256.clone();
    store
        .run(move |mut db| {
            install(&mut db, &package, None)?;
            assert!(install(&mut db, &package, None).is_err());
            activate(&mut db, &package.key, &package.sha256, "project-a", true)
        })
        .await
        .unwrap();
    assert!(active(&store, Some("project-b")).await.unwrap().is_empty());
    let reopened = ChatStore::new(folder.path().into());
    let selected = active(&reopened, Some("project-a"))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(instructions(&reopened, Some("project-b"), &selected)
        .await
        .is_err());
    assert_eq!(
        instructions(&reopened, Some("project-a"), &selected)
            .await
            .unwrap()
            .1,
        "Record provenance, assumptions and evidence."
    );
    let replacement = archive::parse(
        "SKILL.md",
        SKILL
            .replace("Record provenance", "Verify provenance")
            .as_bytes(),
    )
    .unwrap();
    let updated = replacement.sha256.clone();
    reopened
        .run(move |mut db| {
            install(&mut db, &replacement, Some(&digest))?;
            assert!(remove(&mut db, &key, &digest).is_err());
            Ok(())
        })
        .await
        .unwrap();
    assert!(instructions(&reopened, Some("project-a"), &selected)
        .await
        .is_err());
    let revised = active(&reopened, Some("project-a"))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(instructions(&reopened, Some("project-a"), &revised)
        .await
        .unwrap()
        .1
        .contains("Verify provenance"));
    let key = revised.package.clone();
    reopened
        .run(move |mut db| remove(&mut db, &key, &updated))
        .await
        .unwrap();
    assert!(active(&reopened, Some("project-a"))
        .await
        .unwrap()
        .is_empty());
    assert!(instructions(&reopened, Some("project-a"), &revised)
        .await
        .is_err());
}

#[tokio::test]
async fn local_promotion_defaults_and_overrides_drive_the_effective_model_material() {
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let base = archive::parse("SKILL.md", SKILL.as_bytes()).unwrap();
    let a = base.clone();
    store
        .run(move |mut conn| {
            scopes::install(&mut conn, &a, Scope::Project, Some("a"), None)?;
            assert!(scopes::promote(&mut conn, "b", &a.key, &a.sha256).is_err());
            scopes::promote(&mut conn, "a", &a.key, &a.sha256)
        })
        .await
        .unwrap();
    let b = active(&store, Some("b")).await.unwrap().pop().unwrap();
    assert_eq!(b.scope, Scope::Global);
    assert_eq!(
        active(&store, Some("a")).await.unwrap()[0].scope,
        Scope::Project
    );
    let alt = archive::parse(
        "SKILL.md",
        SKILL
            .replace("Record provenance", "Local replacement")
            .as_bytes(),
    )
    .unwrap();
    let key = alt.key.clone();
    let sha = alt.sha256.clone();
    let shared = base.sha256.clone();
    store
        .run(move |mut conn| {
            scopes::install(&mut conn, &alt, Scope::Project, Some("a"), Some(&shared))?;
            assert!(scopes::promote(&mut conn, "a", &key, &sha).is_err());
            assert_eq!(digest(&conn, &key)?.as_deref(), Some(shared.as_str()));
            assert!(scopes::configure(
                &mut conn,
                &key,
                &shared,
                Scope::Project,
                Some("a"),
                Some(false)
            )
            .is_err());
            scopes::configure(
                &mut conn,
                &key,
                &shared,
                Scope::Project,
                Some("b"),
                Some(false),
            )?;
            scopes::configure(&mut conn, &key, &shared, Scope::Global, None, Some(false))?;
            let rows = list(&conn, Some("a"), false)?;
            assert_eq!(rows.len(), 2);
            assert!(rows[0].preferred && !rows[1].preferred);
            assert_eq!(rows[0].project_override, Some(true));
            Ok(())
        })
        .await
        .unwrap();
    let reopened = ChatStore::new(data.path().into());
    let a = active(&reopened, Some("a")).await.unwrap().pop().unwrap();
    assert!(instructions(&reopened, Some("a"), &a)
        .await
        .unwrap()
        .1
        .starts_with("Local replacement"));
    assert!(active(&reopened, Some("b")).await.unwrap().is_empty());
    assert!(instructions(&reopened, Some("b"), &b).await.is_err());
    let key = base.key.clone();
    let sha = base.sha256.clone();
    let local_sha = a.digest.clone();
    reopened
        .run(move |mut conn| {
            scopes::configure(&mut conn, &key, &sha, Scope::Global, None, Some(true))?;
            assert_eq!(
                list(&conn, Some("b"), false)?[0].project_override,
                Some(false)
            );
            scopes::configure(&mut conn, &key, &sha, Scope::Project, Some("b"), None)?;
            scopes::remove_local(&mut conn, "a", &key, &local_sha)
        })
        .await
        .unwrap();
    assert!(instructions(&reopened, Some("a"), &a).await.is_err());
    for project in ["a", "b", "c"] {
        let selected = active(&reopened, Some(project))
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(selected.scope, Scope::Global);
        assert_eq!(
            instructions(&reopened, Some(project), &selected)
                .await
                .unwrap()
                .1,
            base.skills[0].body
        );
    }
}

#[tokio::test]
async fn personal_project_file_and_bundled_skill_keep_precedence_and_remain_unmodified() {
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let path = project.path().to_str().unwrap();
    let store = ChatStore::new(data.path().into());
    let skill = archive::parse("SKILL.md", SKILL.as_bytes()).unwrap();
    assert!(archive::parse(
        "SKILL.md",
        SKILL.replace("audit-trail", "search-strategy").as_bytes(),
    )
    .is_err());
    store
        .run(move |mut conn| scopes::install(&mut conn, &skill, Scope::Global, None, None))
        .await
        .unwrap();
    let selected = active(&store, Some(path)).await.unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].skill, "audit-trail");
    let dir = project.path().join(".agents/skills/audit-trail");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("SKILL.md");
    let text="---\nname: audit-trail\ndescription: Local review.\nmetadata: {omicflow-research: \"true\"}\n---\nAuthor's original file.";
    std::fs::write(&file, text).unwrap();
    assert!(active(&store, Some(path)).await.unwrap().is_empty());
    assert!(instructions(&store, Some(path), &selected[0])
        .await
        .is_err());
    let rows = scoped_rows(&store, Some(path), false).await.unwrap();
    assert!(rows.iter().all(|r| !r.preferred));
    assert_eq!(
        rows[0].shadowed_by.as_deref(),
        Some(".agents/skills/audit-trail/SKILL.md")
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), text);
}

#[test]
fn promotion_keeps_an_identical_shared_copy_and_its_saved_default() {
    let mut conn = Connection::open_in_memory().unwrap();
    let p = archive::parse("SKILL.md", SKILL.as_bytes()).unwrap();
    scopes::install(&mut conn, &p, Scope::Global, None, None).unwrap();
    scopes::configure(
        &mut conn,
        &p.key,
        &p.sha256,
        Scope::Global,
        None,
        Some(false),
    )
    .unwrap();
    scopes::install(&mut conn, &p, Scope::Project, Some("one"), None).unwrap();
    scopes::promote(&mut conn, "one", &p.key, &p.sha256).unwrap();
    let shared = list(&conn, Some("other"), false).unwrap().remove(0);
    assert_eq!(shared.scope, Scope::Global);
    assert!(!shared.global_enabled && !shared.enabled);
}

#[test]
fn retains_only_reviewable_https_declarations_from_wisp_and_claude_plugin_roots() {
    let mcp = r#"{"mcpServers":{"library":{"type":"http","url":"https://papers.example/mcp"},"local":{"command":"PRIVATE_COMMAND","env":{"TOKEN":"PRIVATE_VALUE"}}}}"#;
    let claude = r#"{"name":"shared-index","displayName":"Shared index","version":"1.0"}"#;
    let package = archive::parse(
        "claude.zip",
        &zipped(&[
            ("root/.claude-plugin/plugin.json", claude),
            ("root/.mcp.json", mcp),
        ]),
    )
    .unwrap();
    assert!(package.skills.is_empty());
    assert_eq!(package.key, "plugin:shared-index");
    assert_eq!(package.declarations.len(), 2);
    assert!(!serde_json::to_string(&package)
        .unwrap()
        .contains("PRIVATE_"));
    let native = MANIFEST.replace(
        "\"skills\":",
        "\"mcp_servers\":[{\"id\":\"stdio\",\"command\":\"PRIVATE_SCRIPT\"}],\"skills\":",
    );
    let entries = [
        (".wisp-plugin/plugin.json", native.as_str()),
        ("skills/audit-trail/SKILL.md", SKILL),
        (".mcp.json", mcp),
    ];
    let p = archive::parse("native.zip", &zipped(&entries)).unwrap();
    assert_eq!(p.skills.len(), 1);
    assert_eq!(
        p.declarations.iter().filter(|e| e.issue.is_none()).count(),
        1
    );
    assert!(!serde_json::to_string(&p).unwrap().contains("PRIVATE_"));
    let mut db = Connection::open_in_memory().unwrap();
    install(&mut db, &p, None).unwrap();
    let (digest, decls) = plugin_declarations(&db, &p.key, &CredentialSnapshot::read()).unwrap();
    assert_eq!(digest, p.sha256);
    assert_eq!(decls.len(), 3);
    assert!(archive::parse(
        "wrong.zip",
        &zipped(&[
            (".claude-plugin/plugin.json", claude),
            ("untrusted/.mcp.json", mcp)
        ])
    )
    .is_err());
}
