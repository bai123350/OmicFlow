//! Match immutable identifiers only. Never use a title, query, author or the
//! presence of a retraction count as evidence that a particular paper changed.
use super::*;
use std::collections::BTreeSet;

fn article(url: &str) -> Option<String> {
    if let Some(id) = crate::research::pubmed::id_from_url(url) {
        return Some(format!("pmid:{id}"));
    }
    let doi = url.strip_prefix("https://doi.org/")?;
    crate::research::doi::resolver_url(doi)?;
    Some(format!("doi:{}", doi.to_ascii_lowercase()))
}

fn add_pmid(keys: &mut BTreeSet<String>, pmid: &Value) {
    if let Some(id) = pmid
        .as_str()
        .filter(|s| kagent_core::agent::research_loop::valid_pmid(s))
    {
        keys.insert(format!("pmid:{id}"));
    }
}

fn add_pair(keys: &mut BTreeSet<String>, matrix: &Value, samples: &Value) {
    if let (Some(m), Some(s)) = (fingerprint(matrix), fingerprint(samples)) {
        keys.insert(format!("inputs:{m}/{s}"));
    }
}

/// `target` is true when inferring what a notice was about. A whole
/// multi-paper report has no unique subject, so never spread that notice.
pub(super) fn keys(v: &Version, source: Option<usize>, target: bool) -> BTreeSet<String> {
    let d = &v.data;
    let mut ids = BTreeSet::new();
    match v.kind.as_str() {
        "literature" => {
            let index = d["sources"]
                .as_array()
                .or_else(|| d["evidence"]["sources"].as_array());
            if target && source.is_none() && index.is_none_or(|rows| rows.len() != 1) {
                return ids;
            }
            let include = |id: &Value| source.is_none_or(|s| *id == s);
            for row in index.into_iter().flatten().filter(|s| include(&s["id"])) {
                for url in row["urls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    ids.extend(article(url));
                }
            }
            for row in d["pubmed_bibliography"]["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| include(&s["id"]))
            {
                add_pmid(&mut ids, &row["pmid"]);
            }
            if include(&d["pubmed_read"]["source_id"]) {
                add_pmid(&mut ids, &d["pubmed_read"]["pmid"]);
            }
        }
        "discovery" => {
            let papers = d["papers"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let data = d["datasets"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            if target && source.is_none() && papers.len() + data.len() != 1 {
                return ids;
            }
            // Papers use their one-based position in this immutable batch.
            // Some(0) is internal to dataset reads and cannot be a notice target.
            for (i, paper) in papers.iter().enumerate() {
                if source.is_some_and(|n| n != i + 1) {
                    continue;
                }
                for url in paper["identifiers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    ids.extend(article(url));
                }
            }
            if source.is_none_or(|n| n == 0) {
                for item in data {
                    add_pair(&mut ids, &item["matrix_sha256"], &item["samples_sha256"]);
                }
            }
        }
        // Notice about the interpretation of one run must not blanket-block
        // every other run of a different method using these inputs.
        "analysis" if !target => {
            add_pair(
                &mut ids,
                &d["receipt"]["input_sha256"],
                &d["receipt"]["companions"]["samples"]["sha256"],
            );
        }
        _ => {}
    }
    if target
        && ["doi:", "pmid:"]
            .iter()
            .any(|prefix| ids.iter().filter(|key| key.starts_with(prefix)).count() > 1)
    {
        ids.clear()
    }
    ids
}
