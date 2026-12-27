//! Resolve current analysis citations through verified study versions. A
//! manuscript label or a guessed run ID is never sufficient to cross sessions.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn sample_references(
    c: &Connection,
    project: &str,
    session: i64,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    ensure(c)?;
    let rev = latest(c, project)?;
    if rev == 0 {
        return Ok(BTreeMap::new());
    }
    let (draft, _, _) = load(c, project, rev)?;
    let mut links = BTreeMap::<String, BTreeSet<String>>::new();
    let refs = draft.analysis_references().collect::<Vec<_>>();
    if refs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids = refs.iter().map(|x| x.0).collect::<HashSet<_>>();
    let sources = additional_sources(c, project, &draft, &[])?;
    let scoped = c
        .prepare(
            "SELECT id,origin FROM desktop_study_versions WHERE project=?1 AND session=?2
        AND kind='analysis' AND id IN (SELECT value FROM json_each(?3))",
        )
        .map_err(db)?
        .query_map(params![project, session, json!(ids).to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db)?
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(db)?;
    for (version, digest, name, sha, section) in refs {
        let Some(id) = scoped.get(&version) else {
            continue;
        };
        let locator = format!("{id}/{name} SHA-256 {sha}");
        if sources.iter().any(|s| {
            s.kind == "analysis"
                && s.version == version
                && s.digest == digest
                && s.label == name
                && s.locator == locator
        }) {
            links
                .entry(id.clone())
                .or_default()
                .insert(format!("v{rev} · {section} · {name}"));
        }
    }
    Ok(links
        .into_iter()
        .map(|(id, sections)| (id, sections.into_iter().collect()))
        .collect())
}

#[test]
fn sample_references_only_use_verified_artifacts_in_the_same_session() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    ensure(&c).unwrap();
    let study = create(&c, "A", 1, "Study").unwrap();
    append_to(&c,study,Observation{project:"A",session:1,kind:"analysis",origin:"run",title:"",legacy:false},json!({
        "recipe":{"script_sha256":"a".repeat(64)},
        "receipt":{"status":"succeeded","input_sha256":"b".repeat(64),"script_sha256":"a".repeat(64),
            "artifacts":[{"name":"counts.csv","sha256":"c".repeat(64)}]}
    })).unwrap();
    let draft = Draft {
        title: "Study".into(),
        checklists: Vec::new(),
        sections: vec![Section {
            heading: "Results".into(),
            text: "".into(),
            citations: library(&c, "A").unwrap(),
            anchors: vec![],
            displays: vec![],
        }],
    };
    let body = draft.encode().unwrap();
    c.execute(
        "INSERT INTO desktop_manuscripts(project,revision,digest,body) VALUES('A',1,?1,?2)",
        params![hash(&body), body],
    )
    .unwrap();
    assert_eq!(
        sample_references(&c, "A", 1).unwrap()["run"],
        ["v1 · Results · counts.csv"]
    );
    assert!(sample_references(&c, "A", 2).unwrap().is_empty());
    assert!(sample_references(&c, "B", 1).unwrap().is_empty());
}
