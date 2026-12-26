//! Rebuild a read-only paper → passage graph from one checked screening round.
//! Never expand from subjects, identifiers, manual links or cross-paper claims.
use super::*;
use screening::{Paper, Source};
mod recall;
pub(crate) use recall::Expected;

pub(super) struct Scope {
    study: i64,
    round: i64,
    title: String,
    revision: String,
    included: Vec<Paper>,
    blocked: usize,
    dates: BTreeMap<i64, String>,
}

fn paper_id(paper: &Paper) -> String {
    format!("paper:{}", paper.id)
}

fn source_id(source: &Source) -> String {
    format!("v{}:source:{}", source.version, source.locator)
}

impl Scope {
    pub(super) fn load(
        c: &Connection,
        project: &str,
        session: i64,
        study: i64,
        round: i64,
    ) -> Result<Self, String> {
        // Checks the active study, round, history, hashes and current citability.
        let papers = screening::marked(c, project, session, study, round)?;
        let (title, version): (String, i64) = c
            .query_row(
                "SELECT s.title,r.revision FROM desktop_studies s JOIN desktop_screen_rounds r
             ON s.id=r.study WHERE s.project=?1 AND s.id=?2 AND r.round=?3",
                params![project, study, round],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db)?;
        let total = papers.len();
        let included: Vec<_> = papers
            .into_iter()
            .filter_map(|(paper, blocked)| (!blocked && !paper.sources.is_empty()).then_some(paper))
            .collect();
        // The round revision alone does not change when a source is withdrawn.
        let pins: Vec<_> = included
            .iter()
            .flat_map(|paper| {
                paper
                    .sources
                    .iter()
                    .map(|source| (&paper.id, source.version, &source.digest, &source.locator))
            })
            .collect();
        let revision = fingerprint((project, session, study, round, version, total, &pins))?;
        let mut dates = BTreeMap::new();
        let mut q = c.prepare("SELECT created FROM desktop_study_versions WHERE project=?1 AND study=?2 AND id=?3").map_err(db)?;
        for (_, id, _, _) in pins {
            if let std::collections::btree_map::Entry::Vacant(slot) = dates.entry(id) {
                slot.insert(
                    q.query_row(params![project, study, id], |r| r.get(0))
                        .map_err(db)?,
                );
            }
        }
        Ok(Self {
            study,
            round,
            title,
            revision,
            blocked: total - included.len(),
            included,
            dates,
        })
    }

    pub(super) fn graph(&self) -> Value {
        let mut graph = Graph {
            study: Some(self.study),
            title: self.title.clone(),
            ..Graph::default()
        };
        let mut readable = 0;
        for paper in &self.included {
            let id = paper_id(paper);
            let first = &paper.sources[0];
            graph.nodes.insert(
                id.clone(),
                Node {
                    kind: "paper",
                    title: paper.title.clone(),
                    detail: paper.urls.join("\n"),
                    locator: first.locator.clone(),
                    version: first.version,
                    digest: first.digest.clone(),
                    created: self.dates[&first.version].clone(),
                    warning: String::new(),
                },
            );
            for source in &paper.sources {
                let key = source_id(source);
                let mut text: String = source.text.chars().take(400).collect();
                if text.len() < source.text.len() {
                    text.push('…');
                }
                if !text.trim().is_empty() {
                    readable += 1;
                }
                let page = source
                    .page
                    .map(|n| format!(" · p. {n}"))
                    .unwrap_or_default();
                graph.nodes.insert(
                    key.clone(),
                    Node {
                        kind: "passage",
                        title: format!("{} · {}{page}", source.database, source.level),
                        detail: text,
                        locator: source.locator.clone(),
                        version: source.version,
                        digest: source.digest.clone(),
                        created: self.dates[&source.version].clone(),
                        warning: String::new(),
                    },
                );
                graph.edges.insert(Edge {
                    from: id.clone(),
                    to: key,
                    kind: "contains",
                    detail: String::new(),
                });
            }
        }
        let mut value = json!(graph);
        value["round"] = json!(self.round);
        value["revision"] = json!(self.revision);
        value["included"] = json!(self.included.len());
        value["blocked"] = json!(self.blocked);
        value["readable"] = json!(readable);
        value
    }

    pub(super) fn ask(
        &self,
        revision: &str,
        question: &str,
        expected: Option<&[Expected]>,
    ) -> Result<Value, String> {
        if revision != self.revision {
            return Err("筛选决定、纳入范围或可引用版本已变化，请刷新图谱并重新提问。".into());
        }
        let question = question.trim();
        if question.chars().count() > 240
            || question.chars().any(char::is_control)
            || CredentialSnapshot::read().contains_key(question)
        {
            return Err("问题最多 240 字，请移除凭据和控制字符。".into());
        }
        let terms = keywords(question);
        if terms.is_empty() {
            return Err("请提供可在论文原文中检索的关键词。".into());
        }
        let mut hits = Vec::new();
        for paper in &self.included {
            // One best passage per paper; title-only matches are not evidence.
            let mut best = None;
            for source in &paper.sources {
                for sentence in source
                    .text
                    .split_inclusive(['。', '！', '？', '!', '?', '\n'])
                    .flat_map(|s| s.split(". "))
                {
                    let sentence = sentence.trim();
                    if sentence.is_empty() {
                        continue;
                    }
                    let normalized = sentence.to_lowercase();
                    let mut score = 0;
                    let mut offset = usize::MAX;
                    for term in &terms {
                        let found = normalized.match_indices(term).find(|(at, _)| {
                            !term.is_ascii()
                                || (!normalized[..*at]
                                    .ends_with(|c: char| c.is_ascii_alphanumeric())
                                    && !normalized[*at + term.len()..]
                                        .starts_with(|c: char| c.is_ascii_alphanumeric()))
                        });
                        if let Some((at, _)) = found {
                            score += 1;
                            offset = offset.min(at);
                        }
                    }
                    if score > 0 && best.as_ref().is_none_or(|(n, _, _)| score > *n) {
                        let index = normalized[..offset].chars().count();
                        let quote: String = sentence
                            .chars()
                            .skip(index.saturating_sub(120))
                            .take(400)
                            .collect();
                        if crate::models::contains_paper_quote(&source.text, &quote) {
                            best = Some((score, source, quote));
                        }
                    }
                }
            }
            if let Some((score, source, quote)) = best {
                hits.push((score, json!({"paper":paper_id(paper),"source":source_id(source),
                    "quote":quote,"page":source.page,"version":source.version,"locator":source.locator,
                    "digest":source.digest})));
            }
        }
        hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let total = hits.len();
        let recall = expected
            .map(|judgments| self.recall(judgments, &hits))
            .transpose()?;
        let answers: Vec<_> = hits.into_iter().take(6).map(|(_, value)| value).collect();
        Ok(
            json!({"study":self.study,"round":self.round,"revision":self.revision,"total":total,"answers":answers,"recall":recall}),
        )
    }
}

// Word boundaries for English and overlapping character pairs for Chinese.
// Avoid single common characters matching unrelated papers.
fn keywords(question: &str) -> BTreeSet<String> {
    let mut terms = BTreeSet::new();
    let mut previous = None;
    let lower = question.to_lowercase();
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.len() >= 2
            && !matches!(
                word,
                "what"
                    | "where"
                    | "with"
                    | "when"
                    | "which"
                    | "was"
                    | "were"
                    | "are"
                    | "how"
                    | "the"
                    | "did"
                    | "does"
                    | "and"
                    | "for"
                    | "in"
                    | "is"
                    | "to"
                    | "of"
                    | "on"
                    | "an"
                    | "do"
            )
        {
            terms.insert(word.to_string());
        }
    }
    for c in lower.chars() {
        if ('一'..='鿿').contains(&c) {
            if let Some(last) = previous {
                let term = format!("{last}{c}");
                if !matches!(
                    term.as_str(),
                    "什么" | "如何" | "是否" | "哪些" | "多少" | "有何" | "怎么" | "为何" | "请问"
                ) {
                    terms.insert(term);
                }
            }
            previous = Some(c);
        } else {
            previous = None;
        }
    }
    terms
}
