//! Typed relations in the archive. Never infer links from matching titles,
//! directory paths, or a source ordinal in another version.
use super::*;
use crate::research::{doi, pubmed};

fn key(version: i64, locator: &str) -> String {
    format!("v{version}:{locator}")
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn short(value: &str) -> String {
    let mut chars = value.trim().chars();
    let mut s: String = chars.by_ref().take(512).collect();
    if chars.next().is_some() {
        s.push('…');
    }
    s
}

fn sha(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn paper_key(url: &str) -> Option<String> {
    if let Some(pmid) = pubmed::id_from_url(url) {
        return Some(format!("PMID {pmid}"));
    }
    let doi = url.strip_prefix("https://doi.org/")?;
    doi::resolver_url(doi)?;
    Some(format!("DOI {}", doi.to_ascii_lowercase()))
}

impl Graph {
    fn node(
        &mut self,
        v: &Version,
        locator: &str,
        kind: &'static str,
        title: &str,
        detail: &str,
    ) -> String {
        let id = key(v.id, locator);
        self.nodes.insert(
            id.clone(),
            Node {
                version: v.id,
                digest: v.digest.clone(),
                created: v.created.clone(),
                kind,
                locator: locator.to_owned(),
                title: short(title),
                detail: short(detail),
                warning: if v.data["pending"] == true {
                    "尚未收到完整回执。".into()
                } else {
                    short(string(&v.data["validation_warning"]))
                },
            },
        );
        id
    }

    fn edge(&mut self, from: &str, to: &str, kind: &'static str, detail: &str) {
        self.edges.insert(Edge {
            from: from.into(),
            to: to.into(),
            kind,
            detail: short(detail),
        });
    }

    // A shared identifier is a navigational relation only. Keep observations
    // distinct, including repetitions, contrary results and superseded records.
    fn identify(&mut self, id: &str, identity: String) {
        if let Some(other) = self.identities.get(&identity).cloned() {
            if other != id {
                self.edge(id, &other, "identifier", &identity);
            }
        } else {
            self.identities.insert(identity, id.into());
        }
    }

    pub(super) fn project(
        &mut self,
        c: &Connection,
        project: &str,
        study: i64,
        v: &Version,
    ) -> Result<(), String> {
        let d = &v.data;
        let kind = match v.kind.as_str() {
            "discovery" | "literature" => "search",
            "hypothesis" => "hypothesis",
            "analysis" => "experiment",
            "validation" => "plan",
            "observation" => "finding",
            "notice" => "notice",
            _ => return Ok(()),
        };
        let name = [&d["question"], &d["phenomenon"], &d["recipe"]["name"]]
            .into_iter()
            .find_map(Value::as_str)
            .unwrap_or(&v.origin);
        let detail = d["summary"]
            .as_str()
            .unwrap_or_else(|| string(&d["status"]));
        let root = self.node(v, "$", kind, name, detail);
        match kind {
            "search" => self.sources(c, project, study, v, &root)?,
            "experiment" => self.experiment(v, &root),
            "hypothesis" => {
                for (i, h) in array(&d["explanations"]).iter().enumerate() {
                    let id = self.node(
                        v,
                        &format!("explanations[{i}]"),
                        "prediction",
                        string(&h["explanation"]),
                        string(&h["prediction"]),
                    );
                    self.edge(&root, &id, "proposes", "");
                }
            }
            "notice" => {
                let target = json!({"version":d["target"], "digest":d["target_sha256"],
                    "source_id":d["source_id"], "locator":"$"});
                self.reference(v, &root, &target, "flags");
            }
            _ => (),
        }
        for link in array(&d["evidence"]) {
            self.reference(v, &root, link, "basis");
        }
        Ok(())
    }

    fn sources(
        &mut self,
        c: &Connection,
        project: &str,
        study: i64,
        v: &Version,
        root: &str,
    ) -> Result<(), String> {
        let d = &v.data;
        let joint = v.kind == "discovery";
        let rows = if joint {
            array(&d["papers"])
        } else {
            d["sources"]
                .as_array()
                .filter(|r| !r.is_empty())
                .map(Vec::as_slice)
                .unwrap_or_else(|| array(&d["evidence"]["sources"]))
        };
        let mut ids = BTreeSet::new();
        let mut locations = Vec::new();
        for (i, paper) in rows.iter().enumerate() {
            let source = if joint {
                i + 1
            } else {
                let Some(n) = paper["id"].as_u64().filter(|n| *n > 0) else {
                    self.unresolved += 1;
                    continue;
                };
                n as usize
            };
            if !ids.insert(source) {
                return Err("归档文献来源编号重复，无法可靠地追溯。".into());
            }
            let mut keys = array(&paper[if joint { "identifiers" } else { "urls" }])
                .iter()
                .chain([&paper["url"]])
                .filter_map(|url| paper_key(string(url)))
                .collect::<BTreeSet<_>>();
            for r in array(&d["pubmed_bibliography"]["sources"])
                .iter()
                .filter(|r| r["id"] == source)
                .chain(std::iter::once(&d["pubmed_read"]).filter(|r| r["source_id"] == source))
            {
                if let Some(pmid) = r["pmid"]
                    .as_str()
                    .filter(|s| kagent_core::agent::research_loop::valid_pmid(s))
                {
                    keys.insert(format!("PMID {pmid}"));
                }
            }
            let locator = if joint {
                format!("papers[{i}]")
            } else {
                format!("sources[{source}]")
            };
            let metadata = keys.iter().cloned().collect::<Vec<_>>().join(" · ");
            let id = self.node(v, &locator, "paper", string(&paper["title"]), &metadata);
            self.edge(root, &id, "lists", string(&paper["level"]));
            for identity in keys {
                self.identify(&id, identity);
            }
            locations.push((id, source));
        }
        let datasets = array(&d["datasets"]);
        for (i, item) in datasets.iter().enumerate() {
            let id = self.node(
                v,
                &format!("datasets[{i}]"),
                "dataset",
                string(&item["title"]),
                &format!(
                    "{} {}",
                    string(&item["eligibility"]),
                    string(&item["version"])
                ),
            );
            self.edge(root, &id, "lists", "");
            // The discovery resolver writes one-based ordinals scoped to this
            // archive version. Declared relations never certify data use.
            for (field, target, size, kind) in [
                ("related_papers", "papers", rows.len(), "repository"),
                ("declared_repository_matches", "datasets", i, "declared"),
            ] {
                for n in array(&item[field]).iter().filter_map(Value::as_u64) {
                    if n == 0 || n > size as u64 {
                        self.unresolved += 1;
                        continue;
                    }
                    let to = key(v.id, &format!("{target}[{}]", n - 1));
                    if self.nodes.contains_key(&to) {
                        self.edge(&id, &to, kind, "");
                    }
                }
            }
            locations.push((id, 0));
        }
        // A notice may concern a single paper, not its whole batch.
        if !self.nodes[root].warning.is_empty() {
            let candidates = locations
                .iter()
                .map(|(_, n)| (study, v.id, Some(*n)))
                .collect::<Vec<_>>();
            let allowed = validation::citable(c, project, &candidates)?;
            for ((id, _), ok) in locations.into_iter().zip(allowed) {
                if ok {
                    self.nodes.get_mut(&id).unwrap().warning.clear();
                }
            }
        }
        if !joint {
            self.claims(v, root);
        }
        Ok(())
    }

    fn claims(&mut self, v: &Version, root: &str) {
        let d = &v.data;
        for (index, claim) in array(&d["evidence"]["claims"]).iter().enumerate() {
            let id = self.node(
                v,
                &format!("evidence.claims[{index}]"),
                "claim",
                string(&claim["text"]),
                string(&claim["conditions"]),
            );
            self.edge(root, &id, "interprets", "");
            let status =
                literature_summary::ClaimStatus::deserialize(&d["assessment"]["claims"][index]);
            let mut supported = false;
            let mut changed = false;
            if let Ok(status) = status {
                for &entry in &status.matched_entries {
                    let quote = &claim["evidence"][entry];
                    let Some(source) = quote["source_id"].as_u64().map(|s| s as usize) else {
                        continue;
                    };
                    let paper = key(v.id, &format!("sources[{source}]"));
                    let Some(node) = self.nodes.get(&paper) else {
                        continue;
                    };
                    let text = string(&quote["quote"]);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let kind = match string(&quote["relation"]) {
                        "supports" if status.supporting_source_ids.contains(&source) => "supports",
                        "contradicts" if status.contrary_source_ids.contains(&source) => {
                            "contradicts"
                        }
                        _ => continue,
                    };
                    changed |= !node.warning.is_empty();
                    supported |= kind == "supports" && status.traceable();
                    self.edge(&paper, &id, kind, text);
                }
            }
            let node = self.nodes.get_mut(&id).unwrap();
            if supported && !changed {
                node.warning.clear();
            } else if node.warning.is_empty() {
                node.warning = "证据不足或存在冲突，请核对引文。".into();
            }
        }
    }

    fn experiment(&mut self, v: &Version, root: &str) {
        let d = &v.data;
        let r = &d["receipt"];
        self.nodes.get_mut(root).unwrap().detail =
            format!("{} · {}", v.origin, string(&r["status"]));
        let recipe = &d["recipe"];
        let Some(script) = sha(&recipe["script_sha256"]) else {
            return;
        };
        let method = self.node(v, "recipe", "method", string(&recipe["script"]), script);
        self.edge(root, &method, "uses", "");
        self.identify(&method, format!("SHA-256 {script}"));
        let lock = &recipe["environment_lock"];
        if r["status"] != "succeeded"
            || sha(&r["script_sha256"]) != Some(script)
            || sha(&r["input_sha256"]).is_none()
            || (!lock.is_null()
                && (sha(&lock["sha256"]).is_none() || lock["sha256"] != r["environment"]["sha256"]))
        {
            return;
        }
        for (name, value) in r["metrics"].as_object().into_iter().flatten() {
            if !value.is_number() {
                continue;
            }
            let unit = r["units"][name]
                .as_str()
                .or_else(|| {
                    (name == "effect")
                        .then(|| r["comparison"]["unit"].as_str())
                        .flatten()
                })
                .unwrap_or_else(|| string(&r["unit"]));
            let id = self.node(
                v,
                &format!("receipt.metrics.{name}"),
                "metric",
                name,
                &format!("{value} {unit}"),
            );
            self.edge(root, &id, "measured", "");
        }
    }

    fn reference(&mut self, v: &Version, root: &str, link: &Value, kind: &'static str) {
        let Some(version) = link["version"].as_i64().filter(|id| *id < v.id) else {
            self.unresolved += 1;
            return;
        };
        let locator = string(&link["locator"]);
        let target = match link["source_id"].as_u64().filter(|id| *id > 0) {
            Some(id) => format!("sources[{id}]"),
            None if matches!(locator, "rule" | "target") => "$".into(),
            None => locator.to_owned(),
        };
        let edge = Edge {
            from: root.into(),
            to: key(version, &target),
            kind,
            detail: short(locator),
        };
        self.pending.push((edge, string(&link["digest"]).into()));
    }

    pub(super) fn resolve(&mut self) {
        for (mut edge, digest) in self.pending.drain(..) {
            if !self.nodes.contains_key(&edge.to) {
                // Joint paper locators are array indices. Notice source IDs are one-based.
                if let Some((version, n)) = edge.to.split_once(":sources[") {
                    if let Some(i) = n
                        .trim_end_matches(']')
                        .parse::<usize>()
                        .ok()
                        .and_then(|id| id.checked_sub(1))
                    {
                        edge.to = format!("{version}:papers[{i}]");
                    }
                }
            }
            if self.nodes.get(&edge.to).is_some_and(|n| n.digest == digest) {
                self.edges.insert(edge);
            } else {
                self.unresolved += 1;
            }
        }
    }
}
