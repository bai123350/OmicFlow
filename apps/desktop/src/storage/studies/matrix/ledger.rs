//! Replaying a bounded, append-only edit stream preserves the original
//! evidence and every human correction. A removed paper retains its history
//! but is only returned when included in this round again.
use super::*;

const LIMIT: usize = 32 * 1024 * 1024;
const CORRUPT: &str = "证据表历史或来源完整性异常，无法核对。";
const HIDDEN: &str = "证据表内容含已配置的模型密钥，已停止读取或写入。";

#[derive(Serialize, Deserialize)]
pub(super) enum Edit {
    Convert {
        batch: conversion::BatchInfo,
        changes: Vec<conversion::Change>,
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
        entry: Box<Entry>,
    },
}

#[derive(Default)]
struct Rows {
    order: Vec<String>,
    observations: BTreeMap<String, Row>,
}

pub(super) type Row = BTreeMap<String, Vec<Cell>>;

// Manual entries can provide a normalized value without specifying its original
// unit. In that case reuse a matching extraction only, never infer from the quote.
fn raw_unit(entry: &Entry, previous: Option<&Cell>) -> String {
    let value = &entry.value;
    let prior = previous.filter(|cell| {
        let old = &cell.entry.value;
        cell.entry.digest == entry.digest
            && old.version == value.version
            && old.locator == value.locator
            && old.quote == value.quote
            && old.raw == value.raw
    });
    if !value.normalized.is_empty()
        && (value.normalized != value.raw
            || prior.is_some_and(|cell| {
                cell.entry.value.normalized == value.normalized
                    && cell.entry.value.unit == value.unit
            }))
    {
        return prior.map(|cell| cell.raw_unit.clone()).unwrap_or_default();
    }
    value.unit.clone()
}

pub(super) struct Table<'a> {
    project: &'a str,
    study: i64,
    round: i64,
    membership: String,
    head: String,
    seq: i64,
    bytes: usize,
    pub fields: Vec<String>,
    pub conversions: BTreeMap<i64, conversion::BatchInfo>,
    rows: BTreeMap<&'a str, Rows>,
    papers: BTreeMap<&'a str, (&'a Paper, bool)>,
}

pub(super) fn fingerprint(data: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).expect("scalar observation fields"))
    )
}

impl<'a> Table<'a> {
    pub(super) fn load(
        c: &Connection,
        project: &'a str,
        study: i64,
        round: i64,
        papers: &'a Batch,
    ) -> Result<Self, String> {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS desktop_evidence_edits(
            project TEXT NOT NULL,study INTEGER NOT NULL,round INTEGER NOT NULL,
            seq INTEGER NOT NULL,created TEXT NOT NULL,body TEXT NOT NULL,digest TEXT NOT NULL,
            PRIMARY KEY(project,study,round,seq),
            FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
        )",
        )
        .map_err(db)?;
        let keys = CredentialSnapshot::read();
        let mut table = Self {
            project,
            study,
            round,
            seq: 0,
            bytes: 0,
            head: String::new(),
            fields: vec![],
            conversions: BTreeMap::new(),
            membership: fingerprint((project, study, round, papers)),
            rows: BTreeMap::new(),
            papers: BTreeMap::new(),
        };
        for (paper, blocked) in papers {
            let key = paper.id.as_str();
            if secret(&json!(paper), &keys) {
                return Err(HIDDEN.into());
            }
            if table.papers.insert(key, (paper, *blocked)).is_some() {
                return Err(CORRUPT.into());
            }
            let mut rows = Rows::default();
            rows.order.push(String::new());
            rows.observations.insert(String::new(), Row::new());
            table.rows.insert(key, rows);
        }
        let mut stmt=c.prepare("SELECT seq,created,body,digest FROM desktop_evidence_edits WHERE project=?1 AND study=?2 AND round=?3 ORDER BY seq").map_err(db)?;
        let mut edits = stmt.query(params![project, study, round]).map_err(db)?;
        while let Some(row) = edits.next().map_err(db)? {
            let seq: i64 = row.get(0).map_err(db)?;
            let created: String = row.get(1).map_err(db)?;
            let body: String = row.get(2).map_err(db)?;
            let digest: String = row.get(3).map_err(db)?;
            if seq != table.seq + 1 || table.checksum(&created, &body) != digest {
                return Err(CORRUPT.into());
            }
            let edit: Edit = serde_json::from_str(&body).map_err(|_| CORRUPT)?;
            if secret(&json!(&edit), &keys) {
                return Err(HIDDEN.into());
            }
            table.replay(edit, created, body.len(), digest)?;
        }
        Ok(table)
    }

    fn checksum(&self, created: &str, body: &str) -> String {
        fingerprint((
            self.project,
            self.study,
            self.round,
            self.seq + 1,
            &self.head,
            created,
            body,
        ))
    }
    pub(super) fn revision(&self) -> String {
        fingerprint((&self.membership, &self.head))
    }
    pub(super) fn append(&mut self, c: &Connection, edit: Edit) -> Result<(), String> {
        if secret(&json!(&edit), &CredentialSnapshot::read()) {
            return Err(HIDDEN.into());
        }
        let body = serde_json::to_string(&edit).map_err(|e| e.to_string())?;
        if self.bytes + body.len() > LIMIT {
            return Err("本轮证据表修订历史已达 32 MiB 上限。".into());
        }
        let created = chrono::Utc::now().to_rfc3339();
        let digest = self.checksum(&created, &body);
        c.execute("INSERT INTO desktop_evidence_edits(project,study,round,seq,created,body,digest) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![self.project,self.study,self.round,self.seq+1,created,body,digest]).map_err(db)?;
        self.replay(edit, created, body.len(), digest)
    }

    fn replay(
        &mut self,
        edit: Edit,
        created: String,
        len: usize,
        digest: String,
    ) -> Result<(), String> {
        self.seq += 1;
        self.head = digest;
        self.bytes += len;
        match edit {
            Edit::Convert { batch, changes } => {
                if batch.count != changes.len() || changes.is_empty() {
                    return Err(CORRUPT.into());
                }
                for change in changes {
                    if let Some((source, blocked)) = self.papers.get(change.paper.as_str()) {
                        let cells = self
                            .rows
                            .get_mut(change.paper.as_str())
                            .and_then(|r| r.observations.get_mut(&change.condition))
                            .and_then(|r| r.get_mut(&batch.field))
                            .ok_or(CORRUPT)?;
                        let previous = cells
                            .last()
                            .filter(|cell| cell.revision == change.revision)
                            .ok_or(CORRUPT)?;
                        cells.push(Cell {
                            raw_unit: previous.raw_unit.clone(),
                            stale: *blocked || !change.entry.available(source),
                            entry: change.entry,
                            revision: self.seq,
                            created: created.clone(),
                        });
                    }
                }
                self.conversions.insert(self.seq, batch);
            }
            Edit::Fields { fields } => self.fields.extend(fields),
            Edit::Row { paper, condition } => {
                if let Some(rows) = self.rows.get_mut(paper.as_str()) {
                    rows.order.push(condition.clone());
                    rows.observations.insert(condition, Row::new());
                }
            }
            Edit::Cell {
                paper,
                condition,
                field,
                entry,
            } => {
                if let Some((source, blocked)) = self.papers.get(paper.as_str()) {
                    let stale = *blocked || !entry.available(source);
                    let row = self
                        .rows
                        .get_mut(paper.as_str())
                        .and_then(|rs| rs.observations.get_mut(&condition))
                        .ok_or(CORRUPT)?;
                    let cells = row.entry(field).or_default();
                    cells.push(Cell {
                        raw_unit: raw_unit(&entry, cells.last()),
                        entry: *entry,
                        created,
                        revision: self.seq,
                        stale,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn check(&self, paper: &str, condition: &str, field: &str) -> Result<(), String> {
        if self.row(paper, condition).is_none() || !self.fields.iter().any(|name| name == field) {
            return Err(STALE.into());
        }
        Ok(())
    }

    pub(super) fn row(&self, paper: &str, condition: &str) -> Option<&Row> {
        self.rows.get(paper)?.observations.get(condition)
    }

    pub(super) fn rows(&self, paper: &str) -> impl Iterator<Item = (&str, &Row)> {
        let rows = &self.rows[paper];
        rows.order
            .iter()
            .map(|name| (name.as_str(), &rows.observations[name]))
    }

    pub(super) fn view(&self, papers: &Batch, rounds: &[i64]) -> Value {
        let mut refs = Vec::new();
        let mut rows = Vec::new();
        for (paper, blocked) in papers {
            let mut item = json!(paper);
            item["key"] = json!(export::key(&paper.id));
            item["blocked"] = json!(blocked);
            refs.push(item);
            for (condition, row) in self.rows(&paper.id) {
                let latest = row
                    .iter()
                    .filter_map(|(field, cells)| cells.last().map(|cell| (field, cell)))
                    .collect::<BTreeMap<_, _>>();
                rows.push(json!({"paper":paper.id,"condition":condition,"cells":latest}));
            }
        }
        json!({"study":self.study,"round":self.round,"rounds":rounds,"revision":self.revision(),
            "fields":self.fields,"papers":refs,"rows":rows,"conversions":self.conversions})
    }
}
