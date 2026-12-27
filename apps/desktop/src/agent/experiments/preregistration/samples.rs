//! Compare subject sets locally. Only the desktop database sees scoped,
//! pseudonymous keys. No raw file, subject or key enters a recipe or response.
use super::{db, init, read, records, transport, ChatStore, Kind, Protocol};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_ROWS: usize = 32_768;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declaration {
    labels: Labels,
    content: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Labels {
    column: String,
    namespace: String,
    version: String,
    purpose: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Preview {
        baseline_id: String,
        input: String,
        declaration: Declaration,
    },
    Record {
        run_id: String,
        declaration: Declaration,
    },
    Read {
        run_id: String,
    },
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    labels: Labels,
    sha256: String,
    subjects: Option<usize>,
    #[serde(skip)]
    keys: BTreeSet<[u8; 32]>,
}

#[derive(Serialize)]
struct Usage {
    run_id: String,
    input: String,
    input_sha256: Option<String>,
    manifest: Option<Manifest>,
    references: Vec<String>,
}

#[derive(Serialize)]
struct Pair {
    dataset: Usage,
    baseline: bool,
    overlap: Option<usize>,
}

#[derive(Serialize)]
pub(crate) struct Report {
    dataset: Usage,
    comparisons: Vec<Pair>,
    overlap: usize,
    disjoint: usize,
    unknown: usize,
    manuscript_available: bool,
}

pub(super) fn ensure(c: &Connection) -> Result<(), String> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_experiment_samples(
        project TEXT NOT NULL, session_id INTEGER NOT NULL, run_id TEXT PRIMARY KEY,
        salt BLOB NOT NULL, manifest TEXT NOT NULL, keys BLOB NOT NULL, fingerprint BLOB NOT NULL);
        CREATE INDEX IF NOT EXISTS desktop_experiment_samples_scope ON desktop_experiment_samples(project,session_id);").map_err(db)
}

fn scope_salt(c: &Connection, project: &str, session: i64) -> Result<Vec<u8>, String> {
    let salt = c.query_row("SELECT salt FROM desktop_experiment_samples WHERE project=?1 AND session_id=?2 LIMIT 1",
        params![project,session],|r|r.get::<_,Vec<u8>>(0)).optional().map_err(db)?;
    Ok(salt.unwrap_or_else(|| uuid::Uuid::new_v4().as_bytes().to_vec()))
}

// A strict one-record-per-line dialect. Quoted separators and doubled quotes
// are allowed. Never infer IDs from a split or malformed record.
pub(in crate::agent::experiments) fn fields(line: &str, sep: char) -> Result<Vec<String>, String> {
    let mut chars = line.chars().peekable();
    let mut values = Vec::new();
    loop {
        if values.len() >= 4096 {
            return Err("样本表列数超过 4096。".into());
        }
        let mut field = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next() {
                    None => return Err("样本表引号不配对或包含跨行字段。".into()),
                    Some('"') if chars.next_if_eq(&'"').is_none() => break,
                    Some(ch) => field.push(ch),
                }
            }
        } else {
            while let Some(ch) = chars.next_if(|&ch| ch != sep) {
                if ch == '"' {
                    return Err("样本表引号无效。".into());
                }
                field.push(ch);
            }
        }
        values.push(field);
        match chars.next() {
            None => return Ok(values),
            Some(ch) if ch == sep => (),
            _ => return Err("样本表分隔符无效。".into()),
        }
    }
}

impl Manifest {
    fn parse(declaration: Declaration, path: &str, salt: &[u8]) -> Result<Self, String> {
        let Declaration { labels, content } = declaration;
        let clean = |s: &str| {
            s.len() <= 128
                && s.trim() == s
                && !s.chars().any(char::is_control)
                && !crate::models::contains_provider_key(s)
        };
        if !clean(&labels.namespace)
            || !clean(&labels.version)
            || !clean(&labels.column)
            || labels.version.is_empty()
            || labels.column.is_empty()
            || !matches!(
                labels.purpose.as_str(),
                "train" | "tune" | "validation" | "test" | "analysis"
            )
            || !matches!(labels.source.as_str(), "primary" | "samples")
        {
            return Err("请检查标识列、命名空间、数据版本和用途。".into());
        }
        if content.len() > MAX_BYTES || content.contains('\0') {
            return Err("请使用不超过 4 MiB 的 UTF-8 样本表。".into());
        }
        let sep = match path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "csv" => ',',
            "tsv" => '\t',
            _ => return Err("所选运行输入需要 CSV 或 TSV。".into()),
        };
        let mut lines = content.strip_prefix('\u{feff}').unwrap_or(&content).lines();
        let header = fields(lines.next().ok_or("样本表为空。")?, sep)?;
        if header.iter().any(|name| name.trim().is_empty())
            || header.iter().collect::<BTreeSet<_>>().len() != header.len()
        {
            return Err("样本表缺失表头或存在同名列。".into());
        }
        let idx = header.iter().position(|name| name == &labels.column);
        let mut keys = BTreeSet::new();
        let mut complete = idx.is_some() && !labels.namespace.is_empty();
        for (i, line) in lines.enumerate() {
            if i >= MAX_ROWS {
                return Err("样本表不能超过 32768 条记录。".into());
            }
            let row = fields(line, sep)?;
            if row.len() != header.len() {
                return Err("样本表各行列数须一致。".into());
            }
            let Some(idx) = idx else { continue };
            let id = row[idx].trim();
            if id.is_empty()
                || id.chars().any(char::is_control)
                || matches!(
                    id.to_ascii_lowercase().as_str(),
                    "na" | "nan" | "n/a" | "null"
                )
            {
                complete = false;
            } else if complete {
                keys.insert(
                    Sha256::new()
                        .chain_update(salt)
                        .chain_update(&labels.namespace)
                        .chain_update([0])
                        .chain_update(id)
                        .finalize()
                        .into(),
                );
            }
        }
        if !complete {
            keys.clear();
        }
        Ok(Self {
            labels,
            sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
            subjects: (!keys.is_empty()).then_some(keys.len()),
            keys,
        })
    }

    fn overlap(&self, other: &Self) -> Option<usize> {
        if self.keys.is_empty()
            || other.keys.is_empty()
            || self.labels.namespace.is_empty()
            || self.labels.namespace != other.labels.namespace
        {
            None
        } else {
            Some(self.keys.intersection(&other.keys).count())
        }
    }
}

impl Usage {
    // Discard even pseudonymous keys as soon as a pair has been compared.
    // At most two sets are live, independent of the number of prior runs.
    fn without_keys(mut self) -> Self {
        if let Some(manifest) = &mut self.manifest {
            manifest.keys.clear();
        }
        self
    }
}

pub(super) fn members(c: &Connection, project: &str, session: i64, id: &str) -> Option<String> {
    let m = Registry::open(c, project, session)
        .ok()?
        .measured(id, None)
        .ok()?
        .manifest?;
    if m.keys.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    for key in m.keys {
        hash.update(key);
    }
    Some(format!("{:x}", hash.finalize()))
}

fn checksum(id: &str, salt: &[u8], body: &str, keys: &[u8]) -> Vec<u8> {
    Sha256::new()
        .chain_update(id)
        .chain_update(salt)
        .chain_update(body)
        .chain_update(keys)
        .finalize()
        .to_vec()
}

fn persist(
    c: &Connection,
    project: &str,
    session: i64,
    id: &str,
    salt: &[u8],
    data: &Manifest,
) -> Result<(), String> {
    let count = c
        .query_row(
            "SELECT count(*) FROM desktop_experiment_samples
         WHERE project=?1 AND session_id=?2 AND run_id<>?3",
            params![project, session, id],
            |r| r.get::<_, usize>(0),
        )
        .map_err(db)?;
    if count >= MAX_RECORDS {
        return Err("当前会话最多核对 128 次运行。".into());
    }
    let body = serde_json::to_string(data).map_err(|e| e.to_string())?;
    let bytes = data.keys.iter().flatten().copied().collect::<Vec<_>>();
    let fingerprint = checksum(id, salt, &body, &bytes);
    let saved = c.execute(
        "INSERT INTO desktop_experiment_samples(project,session_id,run_id,salt,manifest,keys,fingerprint)
        VALUES(?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT(run_id) DO UPDATE SET manifest=excluded.manifest,keys=excluded.keys,fingerprint=excluded.fingerprint
        WHERE project=?1 AND session_id=?2 AND salt=?4",
        params![project, session, id, salt, body, bytes, fingerprint],
    ).map_err(db)?;
    if saved != 1 {
        return Err("无法绑定该会话的样本记录。".into());
    }
    Ok(())
}

fn restore(
    c: &Connection,
    project: &str,
    session: i64,
    id: &str,
    salt: &[u8],
) -> Result<Option<Manifest>, String> {
    let stored = c
        .query_row(
            "SELECT manifest,keys,fingerprint FROM desktop_experiment_samples
        WHERE project=?1 AND session_id=?2 AND run_id=?3 AND salt=?4",
            params![project, session, id, salt],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(db)?;
    let Some((body, bytes, fingerprint)) = stored else {
        return Ok(None);
    };
    if bytes.len() > 32 * MAX_ROWS
        || bytes.len() % 32 != 0
        || fingerprint != checksum(id, salt, &body, &bytes)
    {
        return Ok(None);
    }
    let mut data: Manifest = serde_json::from_str(&body).map_err(|_| "样本核对记录无效。")?;
    data.keys = bytes
        .chunks_exact(32)
        .map(|s| s.try_into().unwrap())
        .collect();
    Ok(Some(data))
}

struct Registry<'a> {
    c: &'a Connection,
    project: &'a str,
    session: i64,
    salt: Vec<u8>,
}

impl<'a> Registry<'a> {
    fn open(c: &'a Connection, project: &'a str, session: i64) -> Result<Self, String> {
        ensure(c)?;
        Ok(Self {
            c,
            project,
            session,
            salt: scope_salt(c, project, session)?,
        })
    }

    // A preview may precede measurement on an unlocked recipe. The claim
    // cannot be reused as a completed run until validate_receipt succeeds.
    fn prospective(&self, protocol: &Protocol, declaration: Declaration) -> Result<Usage, String> {
        let recipe = &protocol.recipe;
        let digest = recipe
            .environment_lock
            .as_ref()
            .and_then(|l| l.inputs.get(&protocol.input));
        let (path, expected) = if declaration.labels.source == "samples" {
            (
                recipe.companions.get("samples"),
                recipe
                    .environment_lock
                    .as_ref()
                    .and_then(|l| l.companions.get("samples")),
            )
        } else {
            (recipe.inputs.get(&protocol.input), digest)
        };
        let manifest = Manifest::parse(declaration, path.ok_or("未登记此样本输入。")?, &self.salt)?;
        if expected.is_some_and(|sha| sha != &manifest.sha256) {
            return Err("所选文件与登记输入摘要不同，请重新选择。".into());
        }
        Ok(Usage {
            run_id: String::new(),
            input: protocol.input.clone(),
            input_sha256: digest.cloned(),
            manifest: Some(manifest),
            references: Vec::new(),
        })
    }

    fn measured(&self, id: &str, declaration: Option<Declaration>) -> Result<Usage, String> {
        records::check_id(id)?;
        let run = records::lookup(self.c, self.project, self.session, id)?
            .ok_or("未找到本会话的运行。")?;
        if run.run_id != id || run.project != self.project || run.session_id != self.session {
            return Err("运行与会话不符。".into());
        }
        let receipt =
            transport::validated_receipt(&run, run.receipt.clone().ok_or("尚无运行回执。")?)?;
        if receipt["status"] != "succeeded" {
            return Err("请等待运行成功后再登记样本。".into());
        }
        let input_sha256 = receipt["input_sha256"].as_str().ok_or("缺少主输入摘要。")?;
        let matches = |m: &Manifest| {
            if m.labels.source == "samples" {
                receipt["companions"]["samples"]["sha256"] == m.sha256
            } else {
                input_sha256 == m.sha256
            }
        };
        let manifest = if let Some(declaration) = declaration {
            let path = if declaration.labels.source == "samples" {
                run.recipe.companions.get("samples")
            } else {
                run.recipe.inputs.get(&run.input)
            };
            let data = Manifest::parse(declaration, path.ok_or("未登记此样本输入。")?, &self.salt)?;
            if !matches(&data) {
                return Err("本地文件与运行时输入摘要不同，未保存样本记录。".into());
            }
            persist(self.c, self.project, self.session, id, &self.salt, &data)?;
            Some(data)
        } else {
            restore(self.c, self.project, self.session, id, &self.salt)?.filter(matches)
        };
        Ok(Usage {
            run_id: id.to_owned(),
            input: run.input,
            input_sha256: Some(input_sha256.to_owned()),
            manifest,
            references: Vec::new(),
        })
    }

    fn report(&self, mut dataset: Usage, baseline: Option<String>) -> Result<Report, String> {
        let c = self.c;
        let mut ids = c
            .prepare(
                "SELECT run_id FROM desktop_experiment_samples
             WHERE project=?1 AND session_id=?2 AND run_id<>?3",
            )
            .map_err(db)?
            .query_map(params![self.project, self.session, dataset.run_id], |r| {
                r.get::<_, String>(0)
            })
            .map_err(db)?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(db)?;
        if let Some(id) = &baseline {
            ids.insert(id.clone());
        }
        let references =
            crate::storage::studies::manuscripts::sample_references(c, self.project, self.session);
        let manuscript_available = references.is_ok();
        let mut refs = references.unwrap_or_default();
        dataset.references = refs.remove(&dataset.run_id).unwrap_or_default();
        let mut report = Report {
            dataset,
            comparisons: Vec::new(),
            overlap: 0,
            disjoint: 0,
            unknown: 0,
            manuscript_available,
        };
        for id in ids {
            let first = baseline.as_ref() == Some(&id);
            let mut other = match self.measured(&id, None) {
                Ok(usage) => usage,
                Err(_) if first => Usage {
                    run_id: id.clone(),
                    input: String::new(),
                    input_sha256: None,
                    manifest: None,
                    references: Vec::new(),
                },
                Err(_) => continue, // Other plans still await a successful run.
            };
            other.references = refs.remove(&id).unwrap_or_default();
            let overlap = report
                .dataset
                .manifest
                .as_ref()
                .zip(other.manifest.as_ref())
                .and_then(|(a, b)| a.overlap(b));
            match overlap {
                None => report.unknown += 1,
                Some(0) => report.disjoint += 1,
                Some(_) => report.overlap += 1,
            }
            report.comparisons.push(Pair {
                dataset: other.without_keys(),
                baseline: first,
                overlap,
            });
        }
        report.dataset = report.dataset.without_keys();
        report.comparisons.sort_by_key(|p| !p.baseline);
        Ok(report)
    }

    fn history(&self, run_id: &str, declaration: Option<Declaration>) -> Result<Report, String> {
        let usage = self.measured(run_id, declaration)?;
        let baseline = read(self.c, self.project, self.session, run_id)
            .ok()
            .and_then(|p| p.body.baseline_id);
        self.report(usage, baseline)
    }

    fn execute(self, request: Request) -> Result<Report, String> {
        match request {
            Request::Preview {
                baseline_id,
                input,
                declaration,
            } => {
                let mut plan = read(self.c, self.project, self.session, &baseline_id)?.body;
                plan.input = input;
                plan.kind = Kind::Independent;
                plan.baseline_id = Some(baseline_id.clone());
                plan.validate()?;
                plan.baseline(self.c, self.project, self.session)?;
                let usage = self.prospective(&plan, declaration)?;
                self.report(usage, Some(baseline_id))
            }
            Request::Record {
                run_id,
                declaration,
            } => self.history(&run_id, Some(declaration)),
            Request::Read { run_id } => self.history(&run_id, None),
        }
    }
}

pub(super) fn bind(
    c: &Connection,
    project: &str,
    session: i64,
    id: &str,
    body: &Protocol,
    data: Declaration,
) -> Result<(), String> {
    let reg = Registry::open(c, project, session)?;
    let usage = reg.prospective(body, data)?;
    persist(
        c,
        project,
        session,
        id,
        &reg.salt,
        usage.manifest.as_ref().ok_or("缺少样本清单。")?,
    )
}

pub(super) async fn run(
    store: &ChatStore,
    project: String,
    session: i64,
    request: Request,
) -> Result<Report, String> {
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            init(&tx, session)?;
            let report = Registry::open(&tx, &project, session)?.execute(request)?;
            tx.commit().map_err(db)?;
            Ok(report)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_separators_are_preserved_and_malformed_rows_fail_closed() {
        assert_eq!(
            fields("\"s,1\",\"ok\"\"test\"", ',').unwrap(),
            ["s,1", "ok\"test"]
        );
        assert_eq!(fields("X\tY\t", '\t').unwrap(), ["X", "Y", ""]);
        for bad in ["a\"b,c", "a,\"b", "\"a\"c,b"] {
            assert!(fields(bad, ',').is_err())
        }
    }
}
