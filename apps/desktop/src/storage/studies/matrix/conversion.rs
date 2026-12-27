//! A preview and its commit are built by the same code from a verified table.
//! The client supplies a target, never replacement numbers or evidence.
use super::*;

const RULE: &str = "SI-decimal-v1";
const CONFLICT: &str = "该批单元格已修改、来源失效或不再纳入，整批未撤回。请核对修改记录。";

#[derive(Serialize, Deserialize)]
pub(super) struct BatchInfo {
    pub field: String,
    pub undo: Option<i64>,
    pub count: usize,
    actor: String,
    rule: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Change {
    pub paper: String,
    pub condition: String,
    pub revision: i64,
    before: String,
    unit: String,
    pub entry: Entry,
}

pub(super) struct Plan {
    info: BatchInfo,
    changes: Vec<Change>,
    rows: Vec<Value>,
}

fn scale(unit: &str) -> Option<(&'static str, i32)> {
    Some(match unit {
        "mm" => ("length", -3),
        "cm" => ("length", -2),
        "m" => ("length", 0),
        "km" => ("length", 3),
        "mg" => ("mass", -3),
        "g" => ("mass", 0),
        "kg" => ("mass", 3),
        _ => return None,
    })
}

// Exact base-10 shift. Refuse uncertain ranges, exponents, compound units and
// non-ASCII digits. No floating point or silent rounding, including on undo.
fn shift(s: &str, power: i32) -> Option<String> {
    let s = s.trim();
    let n = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (whole, part) = n.split_once('.').unwrap_or((n, ""));
    if whole.is_empty()
        || n.ends_with('.')
        || n.len() > 60
        || !whole
            .bytes()
            .chain(part.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{whole}{part}");
    let pos = whole.len() as i32 + power;
    let (a, b) = if pos <= 0 {
        (
            "0".into(),
            format!("{}{digits}", "0".repeat((-pos) as usize)),
        )
    } else if pos as usize >= digits.len() {
        (
            format!("{digits}{}", "0".repeat(pos as usize - digits.len())),
            String::new(),
        )
    } else {
        let (a, b) = digits.split_at(pos as usize);
        (a.to_owned(), b.to_owned())
    };
    let b = b.trim_end_matches('0');
    let mut result = a.trim_start_matches('0').to_owned();
    if result.is_empty() {
        result.push('0');
    }
    if !b.is_empty() {
        result.push('.');
        result.push_str(b);
    }
    if s.starts_with('-') && result != "0" {
        result.insert(0, '-');
    }
    Some(result)
}

fn number(value: &Input) -> &str {
    if value.normalized.is_empty() {
        &value.raw
    } else {
        &value.normalized
    }
}

fn convert(entry: &Entry, target: &str) -> Result<Entry, &'static str> {
    let mut next = entry.clone();
    let v = &mut next.value;
    if v.state != Status::Reported {
        return Err("unreported");
    }
    let (kind, from) = scale(&v.unit).ok_or("unit")?;
    let (to_kind, to) = scale(target).ok_or("unit")?;
    if kind != to_kind {
        return Err("unit");
    }
    let normalized = shift(number(v), from - to).ok_or("number")?;
    if v.unit == target {
        return Err("unchanged");
    }
    let explanation = format!("{RULE} · {} → {target} (×10^{})", v.unit, from - to);
    if !v.note.is_empty() {
        v.note.push('\n');
    }
    v.note.push_str(&explanation);
    if !bounded(&v.note, 600, true) {
        return Err("note");
    }
    v.normalized = normalized;
    v.unit = target.into();
    Ok(next)
}

pub(super) fn plan(
    table: &Table,
    papers: &Batch,
    field: String,
    target: String,
    actor: String,
    undo: Option<i64>,
) -> Result<Plan, String> {
    if !label(&actor) || secret(&json!(actor), &CredentialSnapshot::read()) {
        return Err("请填写操作者署名，限 1–80 字，不含凭据。".into());
    }
    if !table.fields.contains(&field) || (undo.is_none() && scale(&target).is_none()) {
        return Err("字段或目标单位不可用。".into());
    }
    let mut changes = vec![];
    let mut rows = vec![];
    for (paper, blocked) in papers {
        for (condition, row) in table.rows(&paper.id) {
            let cells = row.get(&field).map(Vec::as_slice).unwrap_or_default();
            let cell = cells.last();
            let mut preview = json!({"paper":paper.id,"condition":condition});
            if let Some(c) = cell {
                preview["before"] = json!(number(&c.entry.value));
                preview["unit"] = json!(c.entry.value.unit);
                preview["revision"] = json!(c.revision);
            }
            let candidate = match (undo, cell) {
                (Some(id), Some(c)) if c.revision == id => {
                    if c.stale || *blocked || cells.len() < 2 {
                        return Err(CONFLICT.into());
                    }
                    Ok(cells[cells.len() - 2].entry.clone())
                }
                (Some(_), _) => continue,
                (None, Some(c)) if c.stale || *blocked => Err("stale"),
                (None, Some(c)) => convert(&c.entry, &target),
                _ => Err("unread"),
            };
            match candidate {
                Ok(entry) => {
                    let c = cell.ok_or(STALE)?;
                    let original = &c.entry.value;
                    preview["status"] = json!("change");
                    preview["after"] = json!(number(&entry.value));
                    preview["target"] = json!(entry.value.unit);
                    changes.push(Change {
                        paper: paper.id.clone(),
                        condition: condition.into(),
                        revision: c.revision,
                        before: number(original).into(),
                        unit: original.unit.clone(),
                        entry,
                    });
                }
                Err(reason) => preview["status"] = json!(reason),
            }
            rows.push(preview);
        }
    }
    if let Some(id) = undo {
        if table.conversions[&id].count != changes.len() {
            return Err(CONFLICT.into());
        }
    }
    let info = BatchInfo {
        field,
        undo,
        count: changes.len(),
        actor,
        rule: RULE.into(),
    };
    Ok(Plan {
        info,
        changes,
        rows,
    })
}

impl Plan {
    pub(super) fn execute(
        self,
        c: &Connection,
        table: &mut Table,
        token: Option<String>,
    ) -> Result<Option<Value>, String> {
        let expected = ledger::fingerprint((table.revision(), &self.info, &self.changes));
        let Some(token) = token else {
            let preview = json!({"token":expected,"rows":self.rows,"batch":self.info});
            if secret(&preview, &CredentialSnapshot::read()) {
                return Err("预览涉及凭据。".into());
            }
            return Ok(Some(preview));
        };
        if token != expected || self.changes.is_empty() {
            return Err("无可提交的换算或预览已变化，请重新预览。".into());
        }
        table.append(
            c,
            Edit::Convert {
                batch: self.info,
                changes: self.changes,
            },
        )?;
        Ok(None)
    }
}
