//! Reconstruct the inventory from the archive and manuscript history.
//! A content-addressed attachment can back multiple revisions. Never open
//! paths from a package, or treat an attached result as local evidence.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Item {
    name: String,
    version: i64,
    source_digest: String,
    sha256: String,
    sections: BTreeSet<String>,
    bytes: Option<usize>,
}

fn fingerprint(value: &str) -> String {
    if value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()) {
        value.to_ascii_lowercase()
    } else {
        String::new()
    }
}

pub(super) fn verify_files(
    records: &[Record],
    items: &[Item],
) -> Result<BTreeMap<String, usize>, String> {
    verify_with_keys(records, items, &CredentialSnapshot::read())
}

fn verify_with_keys(
    records: &[Record],
    items: &[Item],
    keys: &CredentialSnapshot,
) -> Result<BTreeMap<String, usize>, String> {
    // This also runs on an outer checksum failure, before safe(payload).
    // Both the supplied manifest and reconstructed study labels are untrusted.
    if items.iter().any(|item| {
        keys.contains_key(&item.name)
            || keys.contains_key(&item.source_digest)
            || keys.contains_key(&item.sha256)
            || item.sections.iter().any(|s| keys.contains_key(s))
    }) {
        return Err("产物清单包含已登记的密钥，已停止移交。".into());
    }
    let mut sizes = BTreeMap::new();
    for file in records.iter().filter(|r| r.kind == "artifact") {
        let bytes = STANDARD
            .decode(&file.content)
            .map_err(|_| "产物编码无效。")?;
        if bytes.len() > 8 * 1024 * 1024 || bytes.is_empty() || sizes.len() >= 128 {
            return Err("每份产物须为 1 字节至 8 MiB，每包至多 128 份。".into());
        }
        if keys.contains_key(&String::from_utf8_lossy(&bytes)) {
            return Err("产物包含已登记的密钥，已停止移交。".into());
        }
        let actual = format!("{:x}", Sha256::digest(&bytes));
        if file.title != actual {
            let affected = items
                .iter()
                .filter(|i| i.sha256 == file.title)
                .take(6)
                .map(|i| {
                    format!(
                        "{} v{} ({})",
                        i.name,
                        i.version,
                        i.sections
                            .iter()
                            .take(5)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("、")
                    )
                })
                .collect::<Vec<_>>()
                .join("、");
            return Err(format!("移交产物指纹不符，已停止导入。{affected}"));
        }
        if sizes.insert(actual, bytes.len()).is_some() {
            return Err("包内已有相同产物，请移除重复附件。".into());
        }
    }
    Ok(sizes)
}

pub(super) fn manifest<'a>(
    records: &[Record],
    drafts: impl Iterator<Item = (i64, &'a manuscripts::Draft)>,
) -> Result<Vec<Item>, String> {
    let mut entries = BTreeMap::<_, BTreeSet<String>>::new();
    for record in records.iter().filter(|r| r.kind == "study") {
        let Ok(data) = serde_json::from_str::<Value>(&record.content) else {
            continue;
        };
        let Some(version) = data["version"].as_i64() else {
            continue;
        };
        let Some(source) = data["sha256"].as_str() else {
            continue;
        };
        for artifact in data["artifacts"].as_array().into_iter().flatten() {
            let Some(name) = artifact["name"].as_str() else {
                continue;
            };
            if name.len() > 8192 || source.len() > 64 || entries.len() >= 4096 {
                return Err("产物清单超限。".into());
            }
            let sha = fingerprint(artifact["sha256"].as_str().unwrap_or(""));
            entries
                .entry((version, source.to_owned(), name.to_owned(), sha))
                .or_default();
        }
    }
    let mut budget = LIMIT;
    for (revision, draft) in drafts {
        for (version, source, name, sha, heading) in draft.analysis_references() {
            budget = budget
                .checked_sub(name.len() + source.len() + heading.len() + 100)
                .ok_or("稿件产物清单超限。")?;
            entries
                .entry((
                    version,
                    source.to_owned(),
                    name.to_owned(),
                    fingerprint(sha),
                ))
                .or_default()
                .insert(format!("v{revision} · {heading}"));
        }
    }
    let mut items = entries
        .into_iter()
        .map(|((version, source_digest, name, sha256), sections)| Item {
            name,
            version,
            source_digest,
            sha256,
            sections,
            bytes: None,
        })
        .collect::<Vec<_>>();
    let sizes = verify_files(records, &items)?;
    for key in sizes.keys() {
        if !items.iter().any(|i| &i.sha256 == key) {
            return Err(format!(
                "选中产物未匹配任何分析回执或稿件指纹，请检查文件版本。SHA-256 {key}"
            ));
        }
    }
    for item in &mut items {
        item.bytes = sizes.get(&item.sha256).copied();
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatched_files_never_echo_credentials_from_untrusted_labels() {
        let private = "private-fixture-credential";
        let keys = CredentialSnapshot::new(private, "");
        let file = Record {
            kind: "artifact".into(),
            title: hash("abcd"),
            content: STANDARD.encode(b"abce"),
        };
        for (name, heading) in [(private, "North"), ("winter.png", private)] {
            let item = Item {
                name: name.into(),
                version: 1,
                source_digest: hash("receipt"),
                sha256: file.title.clone(),
                sections: BTreeSet::from([heading.to_string()]),
                bytes: Some(4),
            };
            let error = verify_with_keys(std::slice::from_ref(&file), &[item], &keys).unwrap_err();
            assert!(error.contains("密钥") && !error.contains(private));
        }
        let sensitive = Record {
            kind: "artifact".into(),
            title: hash(private),
            content: STANDARD.encode(private),
        };
        let error = verify_with_keys(&[sensitive], &[], &keys).unwrap_err();
        assert!(error.contains("密钥") && !error.contains(private));
    }

    #[test]
    fn a_same_length_replacement_reports_just_the_affected_figure_and_section() {
        let digest = hash("abcd");
        let source = "d".repeat(64);
        let draft: manuscripts::Draft=serde_json::from_value(json!({"title":"Temperature","sections":[
            {"heading":"North","text":"Observations","citations":[],"displays":[
                {"kind":"figure","caption":"Winter","source":{"kind":"analysis","label":"winter.png",
                "version":3,"url":"","digest":source,"locator":format!("run/winter.png SHA-256 {digest}")}}]},
            {"heading":"South","text":"Summary","citations":[],"displays":[]}
        ]})).unwrap();
        let mut records=vec![Record{kind:"study".into(),title:"Results".into(),content:json!({
            "version":3,"sha256":source,"artifacts":[{"name":"winter.png","sha256":digest},{"name":"other.txt","sha256":hash("1234")}]
        }).to_string()}];
        let build = |r: &[Record]| manifest(r, std::iter::once((1, &draft)));
        assert!(build(&records).unwrap().iter().all(|i| i.bytes.is_none()));
        records.push(Record {
            kind: "artifact".into(),
            title: digest,
            content: STANDARD.encode(b"abcd"),
        });
        let items = build(&records).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items.iter().find(|i| i.name == "winter.png").unwrap().bytes,
            Some(4)
        );
        let payload = Payload {
            format: FORMAT.into(),
            papers: vec![Paper {
                revision: 1,
                created: "now".into(),
                digest: hash(&draft.encode().unwrap()),
                draft,
            }],
            records,
            reviews: vec![],
            artifacts: items,
        };
        let file = encode(&Bundle {
            digest: hash(&encode(&payload).unwrap()),
            payload,
        })
        .unwrap();
        let valid = inspect(&file).unwrap();
        let db = Connection::open_in_memory().unwrap();
        ensure(&db).unwrap();
        restore(&db, "copy", &valid.payload).unwrap();
        assert_eq!(
            view(&db, "copy").unwrap()["artifacts"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let error = inspect(&file.replace(&STANDARD.encode(b"abcd"), &STANDARD.encode(b"abce")))
            .err()
            .unwrap();
        assert!(
            error.contains("winter.png")
                && error.contains("North")
                && !error.contains("South")
                && !error.contains("other.txt")
        );
    }
}
