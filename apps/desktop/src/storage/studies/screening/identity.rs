//! Similarity only proposes pairs. Human rulings affect counts, never evidence IDs.
use super::*;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
pub(super) struct Profile {
    author: Option<String>,
    year: Option<u16>,
    detail: String,
}

impl From<&Value> for Profile {
    fn from(item: &Value) -> Self {
        let mut result = Self {
            detail: item["detail"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect(),
            ..Self::default()
        };
        for data in [
            item,
            &item["bibliography"],
            &item["sources"][0]["record"],
            &item["sources"][0]["abstract"]["bibliography"],
        ] {
            if result.author.is_none() {
                result.author = [&data["authors"][0], &data["author"], &data["authors"]]
                    .iter()
                    .find_map(|a| a.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(|s| s.chars().take(120).collect());
            }
            if result.year.is_none() {
                result.year = [
                    &data["year"],
                    &data["publication_year"],
                    &data["publication_date"],
                ]
                .iter()
                .filter_map(|v| v.as_u64().or_else(|| v.as_str()?.get(..4)?.parse().ok()))
                .find(|n| (1000..=9999).contains(n))
                .map(|n| n as u16);
            }
        }
        result
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Relation {
    SameReport,
    SameStudy,
    Different,
    Defer,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pair {
    ids: [String; 2],
    pins: [String; 2],
    relation: Relation,
    reason: String,
}

pub(super) fn pin(row: &Row) -> String {
    let p = &row.paper;
    ledger::stamp((&p.id, &p.title, &p.urls, &p.sources))
}

// A newly discovered DOI/PMID bridge can swallow an endpoint even before
// either paper has a screening decision or citation key. Keep both addressable.
pub(super) fn check_endpoints(cycle: &Round, rows: &[Row]) -> Result<(), String> {
    if cycle.identities.is_empty() {
        return Ok(());
    }
    let available: HashSet<_> = rows.iter().map(|r| r.paper.id.as_str()).collect();
    if cycle
        .identities
        .iter()
        .flat_map(|pair| &pair.ids)
        .any(|id| !available.contains(id.as_str()))
    {
        return Err("新增标识会合并已人工复核的条目，请另建一轮核对。".into());
    }
    Ok(())
}

type Index<'a> = HashMap<&'a str, (usize, String)>;

fn index(rows: &[Row]) -> Index<'_> {
    rows.iter()
        .enumerate()
        .filter(|(_, r)| !r.blocked)
        .map(|(i, r)| (r.paper.id.as_str(), (i, pin(r))))
        .collect()
}

impl Pair {
    fn current(&self, index: &Index) -> Option<[usize; 2]> {
        let (i, p) = index.get(self.ids[0].as_str())?;
        let (j, q) = index.get(self.ids[1].as_str())?;
        (*p == self.pins[0] && *q == self.pins[1] && i != j).then_some([*i, *j])
    }
}

pub(super) fn record(cycle: &mut Round, rows: &[Row], mut pair: Pair) -> Result<(), String> {
    if pair.current(&index(rows)).is_none() {
        return Err("请选择两份不同、当前有效且版本未变的来源。".into());
    }
    pair.reason = pair.reason.trim().to_owned();
    if pair.reason.is_empty()
        || pair.reason.chars().count() > 1000
        || secret(&json!(pair.reason), &CredentialSnapshot::read())
    {
        return Err("请填写 1–1000 字的复核依据，不得含凭据。".into());
    }
    if pair.ids[0] > pair.ids[1] {
        pair.ids.swap(0, 1);
        pair.pins.swap(0, 1);
    }
    cycle.identities.push(pair);
    groups(cycle, rows, &index(rows))?;
    Ok(())
}

struct Groups(Vec<usize>);

impl Groups {
    fn join(&mut self, i: usize, j: usize) {
        let (a, b) = (self.0[i], self.0[j]);
        if a != b {
            for v in &mut self.0 {
                if *v == b {
                    *v = a;
                }
            }
        }
    }
}

fn groups(cycle: &Round, rows: &[Row], index: &Index) -> Result<(Value, Groups), String> {
    let mut reports = Groups((0..rows.len()).collect());
    let mut studies = Groups(reports.0.clone());
    let mut active = vec![];
    let mut seen = HashSet::new();
    let mut history = vec![];
    for pair in cycle.identities.iter().rev() {
        let current = pair.current(index);
        let latest = seen.insert(&pair.ids);
        history.push(
            json!({"ids":pair.ids,"relation":pair.relation,"reason":pair.reason,
            "latest":latest,"stale":current.is_none()}),
        );
        if !latest {
            continue;
        }
        if let Some([i, j]) = current {
            if pair.relation == Relation::SameReport {
                reports.join(i, j);
            }
            if matches!(pair.relation, Relation::SameReport | Relation::SameStudy) {
                studies.join(i, j);
            }
            active.push((i, j, &pair.relation));
        }
    }
    for (i, j, rel) in active {
        if (*rel == Relation::Different && studies.0[i] == studies.0[j])
            || (*rel == Relation::SameStudy && reports.0[i] == reports.0[j])
        {
            return Err("与已有归组结论冲突，请先将相关结论改为暂缓。".into());
        }
    }
    let mut keys = HashMap::new();
    for &(i, _) in index.values() {
        for url in &rows[i].paper.urls {
            for prefix in [
                "https://doi.org/",
                "https://pubmed.ncbi.nlm.nih.gov/",
                "https://openalex.org/",
            ] {
                if url.starts_with(prefix)
                    && keys
                        .insert((reports.0[i], prefix), url)
                        .is_some_and(|old| old != url)
                {
                    return Err("标识不同，不可判为重复条目。若为同一研究可保留多份报告。".into());
                }
            }
        }
    }
    let counts = |included: bool| {
        let selected = index
            .values()
            .map(|(i, _)| *i)
            .filter(|&i| !included || rows[i].decision == Decision::Include);
        let count = |g: &Groups| {
            selected
                .clone()
                .map(|i| g.0[i])
                .collect::<HashSet<_>>()
                .len()
        };
        json!({"records":selected.clone().count(),"reports":count(&reports),"studies":count(&studies)})
    };
    Ok((
        json!({"all":counts(false),"included":counts(true),"history":history}),
        studies,
    ))
}

// Return identity keys only. Neither paper text nor screening decisions may
// expand the current chat's set of excerpts. Use the study pinned at reservation.
pub(crate) fn hypothesis_families(
    c: &Connection,
    project: &str,
    session: i64,
    plan: &str,
) -> Result<HashMap<String, usize>, String> {
    ensure(c)?;
    let Some((study, round)) = c.query_row(
        "SELECT v.study,s.round FROM desktop_study_versions v JOIN desktop_screen_rounds s ON v.study=s.study
         WHERE v.project=?1 AND v.session=?2 AND v.kind='hypothesis' AND v.origin=?3 ORDER BY s.round DESC LIMIT 1",
        params![project,session,plan], |row| Ok((row.get(0)?,row.get(1)?))
    ).optional().map_err(db)? else {
        return Ok(HashMap::new());
    };
    let cycle = Round::load(c, study, round)?;
    let papers = rows(c, project, &cycle)?;
    let (_, studies) = groups(&cycle, &papers, &index(&papers))?;
    let mut families = HashMap::new();
    for (i, row) in papers.iter().enumerate().filter(|(_, r)| !r.blocked) {
        for url in &row.paper.urls {
            families.insert(url.clone(), studies.0[i]);
        }
    }
    Ok(families)
}

fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .take(256)
        .collect()
}

fn grams(title: &str) -> BTreeSet<[char; 3]> {
    if title == "未提供题名" {
        return BTreeSet::new();
    }
    let mut chars = vec!['^'];
    chars.extend(normalized(title).chars());
    chars.push('$');
    chars.windows(3).map(|s| [s[0], s[1], s[2]]).collect()
}

// Keep at most 8 recent postings per trigram. Score at most 12 neighbours
// per record even when every title shares a very common phrase.
fn candidates(rows: &[Row], history: &[Value]) -> Vec<Value> {
    let decided: HashSet<_> = history
        .iter()
        .filter(|h| h["latest"] == true && h["stale"] == false)
        .filter_map(|h| Some((h["ids"][0].as_str()?, h["ids"][1].as_str()?)))
        .collect();
    let tokens: Vec<_> = rows.iter().map(|r| grams(&r.paper.title)).collect();
    let mut buckets = HashMap::<_, Vec<usize>>::new();
    let mut queue = vec![];
    for (i, row) in rows.iter().enumerate().filter(|(_, r)| !r.blocked) {
        let mut neighbours = BTreeMap::new();
        for gram in &tokens[i] {
            let bucket = buckets.entry(gram).or_default();
            for &j in bucket.iter() {
                *neighbours.entry(j).or_insert(0usize) += 1;
            }
            if bucket.len() == 8 {
                bucket.remove(0);
            }
            bucket.push(i);
        }
        let mut best = neighbours.into_iter().collect::<Vec<_>>();
        best.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        for (j, n) in best.into_iter().take(12) {
            let other = &rows[j];
            let mut ids = [&row.paper.id, &other.paper.id];
            ids.sort();
            if decided.contains(&(ids[0].as_str(), ids[1].as_str())) {
                continue;
            }
            let title = 140 * n / (tokens[i].len() + tokens[j].len());
            if title < 45 {
                continue;
            }
            let mut score = title;
            if let Some((a, b)) = row
                .profile
                .author
                .as_ref()
                .zip(other.profile.author.as_ref())
            {
                if normalized(a) == normalized(b) {
                    score += 20;
                } else {
                    score = score.saturating_sub(20);
                }
            }
            if let Some((a, b)) = row.profile.year.zip(other.profile.year) {
                if a == b {
                    score += 10;
                } else if a.abs_diff(b) > 1 {
                    score -= 10;
                }
            }
            queue.push((score, ids));
        }
    }
    queue.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    queue
        .into_iter()
        .take(1000)
        .map(|(score, ids)| json!({"ids":ids,"score":score}))
        .collect()
}

pub(super) fn view(cycle: &Round, rows: &[Row]) -> Result<Value, String> {
    let index = index(rows);
    let (mut result, _) = groups(cycle, rows, &index)?;
    result["pins"] = json!(index
        .iter()
        .map(|(id, (_, p))| (*id, p))
        .collect::<BTreeMap<_, _>>());
    result["candidates"] = json!(candidates(rows, result["history"].as_array().unwrap()));
    Ok(result)
}
