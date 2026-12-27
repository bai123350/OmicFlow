//! A matrix belongs to one study and one immutable set of screening criteria.
//! Inclusion and evidence are read from screening in the editor's transaction.
//! Only selections and edits are persisted here, never a second copy of the library.
use super::screening::{self, Paper, Source};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod conversion;
mod export;
mod ledger;
#[cfg(test)]
mod pipeline;
#[cfg(test)]
mod tests;
pub(super) mod text;
use export::Export;
use ledger::{Edit, Table};

const STALE: &str = "课题、纳入记录或证据表已更改，请保留修改并刷新。";

#[derive(Deserialize)]
pub(crate) struct Request {
    study: Option<i64>,
    round: Option<i64>,
    revision: Option<String>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Read,
    Convert {
        field: String,
        target: String,
        actor: String,
        token: Option<String>,
    },
    UndoConversion {
        batch: i64,
        actor: String,
        token: Option<String>,
    },
    Fields {
        fields: Vec<String>,
    },
    Row {
        paper: String,
        condition: String,
    },
    Cell {
        paper: String,
        condition: String,
        field: String,
        value: Box<Input>,
    },
    History {
        paper: String,
        condition: String,
        field: String,
    },
    Export {
        fields: Vec<String>,
        #[serde(default)]
        quotes: bool,
    },
}

#[derive(PartialEq, Eq, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Reported,
    NotReported,
    Unread,
    Conflict,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf: Option<PdfRegion>,
    state: Status,
    #[serde(default)]
    raw: String,
    #[serde(default)]
    normalized: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    quote: String,
    version: Option<i64>,
    #[serde(default)]
    locator: String,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    note: String,
}

// A user-selected visual locator, never a replacement for the archived source.
// Coordinates are millionths of the rotated page, measured from the top left.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfRegion {
    sha256: String,
    page: u32,
    bounds: [u32; 4],
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ocr: Option<OcrSource>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OcrSource {
    engine: String,
    language: String,
}

impl OcrSource {
    fn valid(&self) -> bool {
        self.engine
            .strip_prefix("Windows.Media.Ocr/")
            .is_some_and(|v| v.parse::<u64>().is_ok())
            && !self.language.is_empty()
            && self.language.len() <= 64
            && self
                .language
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }
}

impl PdfRegion {
    fn supports(&self, raw: &str) -> bool {
        let [left, top, right, bottom] = self.bounds;
        self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && (1..=500).contains(&self.page)
            && left < right
            && top < bottom
            && right <= 1_000_000
            && bottom <= 1_000_000
            && bounded(&self.text, 1600, false)
            && self.ocr.as_ref().is_none_or(OcrSource::valid)
            && text::supports(&self.text, &self.text, raw)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    value: Input,
    digest: String,
    page: Option<u32>,
}

#[derive(Serialize)]
struct Cell {
    #[serde(flatten)]
    entry: Entry,
    revision: i64,
    created: String,
    stale: bool,
    // Derived during replay, never accepted from the client or persisted twice.
    #[serde(skip)]
    raw_unit: String,
}

fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.trim() == s && bounded(s, 80, false)
}

fn bounded(s: &str, limit: usize, multiline: bool) -> bool {
    s.chars().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() && !(multiline && matches!(c, '\t' | '\n' | '\r')))
}

impl Input {
    fn source<'a>(&self, paper: &'a Paper) -> Option<&'a Source> {
        paper
            .sources
            .iter()
            .find(|s| Some(s.version) == self.version && s.locator == self.locator)
    }
    fn pin(self, paper: &Paper) -> Result<Entry, String> {
        if self
            .pdf
            .as_ref()
            .is_some_and(|region| self.state != Status::Reported || !region.supports(&self.raw))
        {
            return Err("请为已报告的原值选择包含完整数值的 PDF 行，或移除定位。".into());
        }
        if !bounded(&self.raw, 360, false)
            || !bounded(&self.normalized, 360, false)
            || !bounded(&self.unit, 80, false)
            || !bounded(&self.quote, 800, true)
            || !bounded(&self.note, 600, true)
        {
            return Err("请检查单元格长度及控制符。原值、规范值限 360 字，单位 80 字，原句 800 字，备注 600 字。".into());
        }
        let source = self.source(paper);
        if (self.version.is_some() || !self.locator.is_empty()) && source.is_none() {
            return Err(STALE.into());
        }
        if self.state != Status::Unread {
            let s = source.ok_or("请先选择与本论文对应的原文或摘要。")?;
            if !matches!(s.level.as_str(), "abstract" | "full_text") || s.text.trim().is_empty() {
                return Err("仅有题录，不能据此填入结果或判断未报告。".into());
            }
            if !s.text.contains(&self.quote) {
                return Err("原句必须逐字来自所选来源。".into());
            }
        } else if !self.quote.is_empty() {
            return Err("未读到的记录不能填写原句。".into());
        }
        if self.state == Status::Reported {
            let s = source.ok_or(STALE)?;
            if !text::supports(&s.text, &self.quote, &self.raw) {
                return Err("请选择包含完整原值的原句，数字不可截断。".into());
            }
            if !self.normalized.is_empty()
                && self.normalized != self.raw
                && self.note.trim().is_empty()
            {
                return Err("规范值与原值不同时，请注明转换依据。".into());
            }
        } else if !self.raw.is_empty() || !self.normalized.is_empty() || !self.unit.is_empty() {
            return Err("未报告、未读到或冲突时，请清空原值、规范值和单位。".into());
        }
        if self.state == Status::Conflict && self.note.trim().is_empty() {
            return Err("请记录哪些提取结果存在冲突。".into());
        }
        Ok(Entry {
            digest: source.map_or_else(String::new, |s| s.digest.clone()),
            page: source.and_then(|s| s.page),
            value: self,
        })
    }
}

impl Entry {
    fn available(&self, paper: &Paper) -> bool {
        if self.value.version.is_none() {
            return self.value.state == Status::Unread;
        }
        self.value.source(paper).is_some_and(|s| {
            s.digest == self.digest
                && s.page == self.page
                && (self.value.state == Status::Unread
                    || (matches!(s.level.as_str(), "abstract" | "full_text")
                        && !s.text.trim().is_empty()
                        && s.text.contains(&self.value.quote)))
        })
    }
}

type Batch = [(Paper, bool)];
type Reply = Result<(Value, Option<Export>), String>;

fn suggestions(papers: &Batch, paper: &str, field: &str) -> Vec<Value> {
    let Ok(item) = find(papers, paper) else {
        return vec![];
    };
    let mut suggestions = vec![];
    for source in &item.sources {
        if !matches!(source.level.as_str(), "abstract" | "full_text") {
            continue;
        }
        for line in source.text.lines() {
            let Some((raw, unit)) = text::candidate(field, line) else {
                continue;
            };
            suggestions.push(json!({"version":source.version,"locator":source.locator,
                "quote":line,"raw":raw,"unit":unit}));
            if suggestions.len() == 20 {
                return suggestions;
            }
        }
    }
    suggestions
}

fn find<'a>(papers: &'a Batch, id: &str) -> Result<&'a Paper, String> {
    match papers.iter().find(|(p, _)| p.id == id) {
        Some((p, false)) => Ok(p),
        Some((_, true)) => Err("该文献已标注变更，请重新核对来源。".into()),
        None => Err(STALE.into()),
    }
}

fn apply(
    c: &Connection,
    project: &str,
    study: i64,
    round: i64,
    rounds: &[i64],
    papers: &Batch,
    request: Request,
) -> Reply {
    let mut table = Table::load(c, project, study, round, papers)?;
    if !matches!(request.action, Action::Read)
        && (request.study != Some(study)
            || request.round != Some(round)
            || request.revision.as_deref() != Some(&table.revision()))
    {
        return Err(STALE.into());
    }
    let mut history = None;
    let mut output = None;
    match request.action {
        Action::Read => (),
        Action::Convert {
            field,
            target,
            actor,
            token,
        } => {
            let plan = conversion::plan(&table, papers, field, target, actor, None)?;
            if let Some(preview) = plan.execute(c, &mut table, token)? {
                return Ok((json!({"preview":preview}), None));
            }
        }
        Action::UndoConversion {
            batch,
            actor,
            token,
        } => {
            let prev = table
                .conversions
                .get(&batch)
                .filter(|b| b.undo.is_none())
                .ok_or("找不到指定的换算批次。")?;
            let plan = conversion::plan(
                &table,
                papers,
                prev.field.clone(),
                String::new(),
                actor,
                Some(batch),
            )?;
            if let Some(preview) = plan.execute(c, &mut table, token)? {
                return Ok((json!({"preview":preview}), None));
            }
        }
        Action::Fields { fields } => {
            let mut seen = table
                .fields
                .iter()
                .map(|s| s.to_lowercase())
                .collect::<BTreeSet<_>>();
            if fields.is_empty()
                || table.fields.len() + fields.len() > 40
                || fields
                    .iter()
                    .any(|s| !label(s) || !seen.insert(s.to_lowercase()))
            {
                return Err("字段名须为 1–80 字、不能重复，共限 40 列。".into());
            }
            table.append(c, Edit::Fields { fields })?;
        }
        Action::Row { paper, condition } => {
            find(papers, &paper)?;
            if !label(&condition) || table.row(&paper, &condition).is_some() {
                return Err("请使用不重复的观测条件，限 1–80 字。".into());
            }
            table.append(c, Edit::Row { paper, condition })?;
        }
        Action::Cell {
            paper,
            condition,
            field,
            value,
        } => {
            let source = find(papers, &paper)?;
            table.check(&paper, &condition, &field)?;
            let entry = value.pin(source)?;
            table.append(
                c,
                Edit::Cell {
                    paper,
                    condition,
                    field,
                    entry: Box::new(entry),
                },
            )?;
        }
        Action::History {
            paper,
            condition,
            field,
        } => {
            table.check(&paper, &condition, &field)?;
            history = Some((
                table
                    .row(&paper, &condition)
                    .and_then(|row| row.get(&field))
                    .into_iter()
                    .flatten()
                    .rev()
                    .map(|cell| json!(cell))
                    .collect::<Vec<_>>(),
                suggestions(papers, &paper, &field),
            ));
        }
        Action::Export { fields, quotes } => {
            output = Some(export::render(&table, papers, &fields, quotes)?)
        }
    }
    let mut response = table.view(papers, rounds);
    if let Some((items, hints)) = history {
        response["history"] = Value::Array(items);
        response["suggestions"] = Value::Array(hints);
    }
    Ok((response, output))
}

fn execute(c: &Connection, project: &str, session: i64, request: Request) -> Reply {
    let (selected, rounds) = screening::rounds(c, project, session)?;
    if request.study.is_some() && request.study != selected
        || request.round.is_some_and(|id| !rounds.contains(&id))
    {
        return Err(STALE.into());
    }
    let Some((study, round)) = selected.zip(request.round.or_else(|| rounds.first().copied()))
    else {
        if !matches!(request.action, Action::Read) {
            return Err(STALE.into());
        }
        return Ok((
            json!({"study":selected,"round":null,"rounds":[],"revision":"","fields":[],"papers":[],"rows":[]}),
            None,
        ));
    };
    let papers = screening::marked(c, project, session, study, round)?;
    apply(c, project, study, round, &rounds, &papers, request)
}

/// Reuse the editor's membership and stale checks. Empty cells count as
/// unread. Missing, conflicting and stale values can never inflate coverage.
pub(crate) fn coverage(c: &Connection, project: &str, session: i64) -> Result<Value, String> {
    let (study, rounds) = screening::rounds(c, project, session)?;
    let Some((study, &round)) = study.zip(rounds.first()) else {
        return Ok(Value::Null);
    };
    let papers = screening::marked(c, project, session, study, round)?;
    let table = Table::load(c, project, study, round, &papers)?;
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut total = 0;
    for (paper, blocked) in &papers {
        for (_, cells) in table.rows(&paper.id) {
            for field in &table.fields {
                total += 1;
                let cell = cells.get(field).and_then(|entries| entries.last());
                let kind = match cell {
                    _ if *blocked || cell.is_some_and(|c| c.stale) => "stale",
                    None => "unread",
                    Some(item) => match item.entry.value.state {
                        Status::Reported if item.entry.value.confirmed => "confirmed",
                        Status::Reported => "unconfirmed",
                        Status::NotReported => "absent",
                        Status::Conflict => "conflict",
                        Status::Unread => "unread",
                    },
                };
                *counts.entry(kind).or_default() += 1;
            }
        }
    }
    Ok(json!({"total":total,"counts":counts,"round":round}))
}

#[tauri::command]
pub(crate) async fn evidence_matrix(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    let project = project_path.clone();
    let (mut data, output) = store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            let result = execute(&tx, &project, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await?;
    if let Some(export) = output {
        let (csv, bib) = projects
            .deliver_matrix(project_path, export.csv, export.bib)
            .await?;
        data["csv_path"] = json!(csv);
        data["bib_path"] = json!(bib);
    }
    Ok(data)
}
