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
