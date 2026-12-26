//! Optional schema for the exact CSV/TSV snapshot used by the registered script.
//! Values never appear in the report. The recipe fixes the rule version and bytes.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rules {
    version: u32,
    rules: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Column {
    name: String,
    kind: String,
    unit: String,
    min: String,
    max: String,
    missing_pct: u8,
    unique: bool,
    outliers: bool,
    severity: String,
}

impl Rules {
    pub(super) fn encode(&self) -> Result<String, String> {
        let mut names = BTreeSet::new();
        let raw = serde_json::to_string(self).map_err(|e| e.to_string())?;
        if !(1..=i32::MAX as u32).contains(&self.version)
            || !(1..=16).contains(&self.rules.len())
            || raw.len() > 8192
        {
            return Err("输入预检须指定正整数版本，1–16 个字段，合计最多 8 KiB。".into());
        }
        for r in &self.rules {
            let clean = |s: &str, n: usize| {
                s.len() <= n && s == s.trim() && !s.chars().any(char::is_control)
            };
            let number = |s: &str| s.len() <= 48 && s.parse::<f64>().is_ok_and(f64::is_finite);
            if r.name.is_empty()
                || !clean(&r.name, 128)
                || !clean(&r.unit, 48)
                || !names.insert(&r.name)
                || !matches!(r.kind.as_str(), "text" | "integer" | "number")
                || !matches!(r.severity.as_str(), "block" | "warn")
                || r.missing_pct > 100
                || (r.kind == "text" && (!r.min.is_empty() || !r.max.is_empty() || r.outliers))
                || (!r.min.is_empty() && !number(&r.min))
                || (!r.max.is_empty() && !number(&r.max))
                || matches!((r.min.parse::<f64>(),r.max.parse::<f64>()),(Ok(a),Ok(b)) if a>b)
            {
                return Err(
                    "请检查预检字段名、单位、数据类型、上下限及缺失比例，字段名不能重复。".into(),
                );
            }
        }
        Ok(raw)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
    version: u32,
    rules_sha256: String,
    input_sha256: String,
    rows: usize,
    issues: Vec<Issue>,
    pub(super) blocked: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Issue {
    rule: usize,
    code: String,
    first_row: usize,
    count: usize,
}

impl Report {
    pub(super) fn matches(&self, rules: &Rules, input: Option<&str>) -> bool {
        if self.rows == 0
            || self.rows > 1_000_000 / rules.rules.len().max(1)
            || self.version != rules.version
            || Some(self.input_sha256.as_str()) != input
            || !super::transport::digest(&self.input_sha256)
            || !rules.encode().is_ok_and(|raw| {
                format!("{:x}", Sha256::digest(raw.as_bytes())) == self.rules_sha256
            })
        {
            return false;
        }
        let mut blocking = false;
        let mut reported = BTreeSet::new();
        for i in &self.issues {
            let Some(rule) = rules.rules.get(i.rule) else {
                return false;
            };
            if i.count == 0 || i.count > self.rows || !reported.insert((i.rule, &i.code)) {
                return false;
            }
            let permitted = i.count * 100 <= self.rows * usize::from(rule.missing_pct);
            let valid = match i.code.as_str() {
                "unit" => !rule.unit.is_empty(),
                "column" => true,
                "range" => !rule.min.is_empty() || !rule.max.is_empty(),
                "duplicate" => rule.unique,
                "type" => rule.kind != "text",
                "missing" => !permitted,
                "allowed_missing" => permitted,
                "outlier" => rule.outliers,
                _ => false,
            };
            let header = matches!(i.code.as_str(), "column" | "unit");
            if !valid
                || (header && (i.first_row != 1 || i.count != 1))
                || (!header && !(2..=self.rows + 1).contains(&i.first_row))
            {
                return false;
            }
            blocking |= rule.severity == "block" && i.code != "allowed_missing";
        }
        blocking == self.blocked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn checks_are_bound_to_the_snapshot_and_rule_version() {
        let mut rules: Rules = serde_json::from_value(json!({"version":1,"rules":[{
            "name":"height","unit":"cm","kind":"integer","min":"1","max":"250","missing_pct":0,
            "unique":false,"outliers":false,"severity":"block"
        }]}))
        .unwrap();
        let raw = rules.encode().unwrap();
        let report = Report {
            version: 1,
            input_sha256: "e".repeat(64),
            rules_sha256: format!("{:x}", Sha256::digest(raw.as_bytes())),
            rows: 2,
            issues: vec![Issue {
                rule: 0,
                code: "range".to_owned(),
                first_row: 2,
                count: 2,
            }],
            blocked: true,
        };
        assert!(report.matches(&rules, Some(&"e".repeat(64))));
        assert!(!report.matches(&rules, Some(&"d".repeat(64))));
        rules.rules[0].max = "251".into();
        assert!(!report.matches(&rules, Some(&"e".repeat(64))));
        rules.rules[0].min = "252".into();
        assert!(rules.encode().is_err());
    }
}
