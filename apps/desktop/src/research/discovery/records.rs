use super::{datasets, Record, Search};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Batch {
    pub records: Vec<(Record, Option<datasets::Metadata>)>,
    pub abstracts: BTreeMap<String, Value>,
    pub omitted: usize,
    pub has_more: Option<bool>,
    pub total: Option<u64>,
    pub excluded_retracted: usize,
}

#[derive(Default)]
struct Candidate {
    ids: BTreeSet<String>,
    databases: BTreeSet<&'static str>,
    lanes: BTreeSet<&'static str>,
    sources: Vec<Value>,
    version: BTreeSet<String>,
    license: BTreeSet<String>,
    access: BTreeSet<String>,
    related: BTreeSet<String>,
}

impl Candidate {
    fn include(
        &mut self,
        position: usize,
        s: &Search,
        ids: BTreeSet<String>,
        record: Record,
        extra: Option<datasets::Metadata>,
        passage: Option<&Value>,
    ) {
        self.ids.extend(ids);
        self.databases.insert(s.database);
        self.lanes.insert(s.lane);
        if let Some(metadata) = &extra {
            self.version.extend(metadata.version.iter().cloned());
            self.license.extend(metadata.license.iter().cloned());
            self.access.extend(metadata.access.iter().cloned());
            self.related
                .extend(metadata.related.iter().map(|r| r.url.to_ascii_lowercase()));
        }
        self.sources.push(
            json!({"search":position,"database":s.database,"lane":s.lane,
            "record":record,"metadata":extra,"abstract":passage}),
        );
    }

    fn view(&self) -> Value {
        let first = &self.sources[0]["record"];
        json!({"title":first["title"],"url":first["url"],"detail":first["detail"],
            "identifiers":self.ids,"databases":self.databases,"lanes":self.lanes,"sources":self.sources})
    }
    fn paper(&self) -> Value {
        let mut row = self.view();
        let mut passages = self
            .sources
            .iter()
            .map(|s| &s["abstract"])
            .filter(|a| !a.is_null());
        row["level"] = json!("bibliography");
        if let Some(first) = passages.next() {
            if passages.any(|p| p != first) {
                row["detail"] = json!("同一题录的摘要回执不一致，请核对各次检索记录。");
                return row;
            }
            row["level"] = json!("abstract");
            row["truncated"] = first["truncated"].clone();
            let label = if first["truncated"] == true {
                "摘要节选，已截断"
            } else {
                "摘要"
            };
            row["detail"] = json!(format!(
                "PMID {} · {label}\n{}",
                first["pmid"].as_str().unwrap_or_default(),
                first["text"].as_str().unwrap_or_default()
            ));
        }
        row
    }
    fn dataset(&self) -> Value {
        let mut row = self.view();
        let restricted = self
            .access
            .iter()
            .any(|v| !matches!(v.as_str(), "open" | "public"));
        let mut reasons = vec!["仅有仓储元数据，未核对数据文件、样本或适用性"];
        if restricted {
            reasons.push("仓储未明确开放文件或存在访问限制");
        }
        if self.access.is_empty() {
            reasons.push("未取得文件访问条件");
        }
        if self.version.is_empty() {
            reasons.push("版本未知");
        }
        if self.version.len() > 1 {
            reasons.push("不同索引的版本声明不一致");
        }
        if self.license.is_empty() {
            reasons.push("许可未知");
        }
        if self.license.len() > 1 {
            reasons.push("许可声明有差异");
        }
        let single = |s: &BTreeSet<String>| {
            if s.len() == 1 {
                json!(s.first())
            } else {
                Value::Null
            }
        };
        row["version"] = single(&self.version);
        row["license"] = single(&self.license);
        row["access"] = if restricted {
            json!("restricted")
        } else if self.access.is_empty() {
            json!("unknown")
        } else {
            json!("declared_open")
        };
        row["eligibility"] = json!(if restricted {
            "blocked"
        } else {
            "metadata_only"
        });
        row["independence"] = json!("unknown");
        row["reasons"] = json!(reasons);
        row
    }
}

#[derive(Default)]
pub(super) struct Index {
    papers: Vec<Candidate>,
    datasets: Vec<Candidate>,
    pub duplicates: usize,
    pub exclusions: Vec<Value>,
}

fn key(url: &str) -> String {
    if url.starts_with("https://doi.org/") {
        url.to_ascii_lowercase()
    } else {
        url.to_owned()
    }
}

fn conflicts(ids: &BTreeSet<String>) -> bool {
    [
        "https://doi.org/",
        "https://pubmed.ncbi.nlm.nih.gov/",
        "https://openalex.org/",
    ]
    .iter()
    .any(|prefix| ids.iter().filter(|id| id.starts_with(*prefix)).count() > 1)
}

impl Index {
    pub fn add(&mut self, pos: usize, query: &Search, batch: Batch) {
        for (count, reason) in [
            (batch.excluded_retracted, "来源标记撤回"),
            (batch.omitted, "身份、类型、地址无效或超出页限制"),
        ] {
            if count > 0 {
                self.exclusions.push(
                    json!({"search":pos,"database":query.database,"reason":reason,"count":count}),
                );
            }
        }
        let targets = if query.lane == "dataset" {
            &mut self.datasets
        } else {
            &mut self.papers
        };
        for (row, extra) in batch.records {
            let ids: BTreeSet<_> = std::iter::once(&row.url)
                .chain(&row.identity_urls)
                .map(|s| key(s))
                .collect();
            let matched: Vec<_> = targets
                .iter()
                .enumerate()
                .filter(|(_, item)| !item.ids.is_disjoint(&ids))
                .map(|(i, _)| i)
                .collect();
            let mut combined = ids.clone();
            for &i in &matched {
                combined.extend(targets[i].ids.clone());
            }
            if conflicts(&combined) {
                self.exclusions.push(json!({"search":pos,"database":query.database,"reason":"来源标识冲突，保留待核记录","record":row}));
                continue;
            }
            // An alias can connect two earlier records. Require consistency of
            // every retained DOI, PMID and work ID before joining the entries.
            let index = if let Some((&first, others)) = matched.split_first() {
                self.duplicates += matched.len();
                for &i in others.iter().rev() {
                    let old = targets.remove(i);
                    let out = &mut targets[first];
                    out.ids.extend(old.ids);
                    out.databases.extend(old.databases);
                    out.lanes.extend(old.lanes);
                    out.sources.extend(old.sources);
                    out.version.extend(old.version);
                    out.license.extend(old.license);
                    out.access.extend(old.access);
                    out.related.extend(old.related);
                }
                first
            } else {
                targets.push(Candidate::default());
                targets.len() - 1
            };
            let passage = batch.abstracts.get(&row.id);
            targets[index].include(pos, query, ids, row, extra, passage);
        }
    }

    pub fn resolve(&self, local: Vec<Value>) -> (Vec<Value>, Vec<Value>) {
        let mut papers: Vec<_> = self.papers.iter().map(Candidate::paper).collect();
        let mut datasets: Vec<_> = self.datasets.iter().map(Candidate::dataset).collect();
        // These are links as reported by the repository, not a claim that
        // the article used that dataset, or that the studies are independent.
        let mut reverse = vec![Vec::new(); papers.len()];
        for (i, data) in self.datasets.iter().enumerate() {
            let mut links = Vec::new();
            for (j, paper) in self.papers.iter().enumerate() {
                if !data.related.is_disjoint(&paper.ids) {
                    links.push(j + 1);
                    reverse[j].push(i + 1);
                }
            }
            datasets[i]["related_papers"] = json!(links);
        }
        for (paper, links) in papers.iter_mut().zip(reverse) {
            paper["related_datasets"] = json!(links);
        }
        // A local pair is an independently checked file version. Never promote
        // repository metadata solely because the project declared its DOI.
        for mut entry in local {
            let ids = entry["identifiers"].as_array().cloned().unwrap_or_default();
            let matches: Vec<_> = self
                .datasets
                .iter()
                .enumerate()
                .filter(|(_, d)| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .any(|id| d.ids.contains(id))
                })
                .map(|(i, _)| i + 1)
                .collect();
            entry["declared_repository_matches"] = json!(matches);
            datasets.push(entry);
        }
        (papers, datasets)
    }
}
