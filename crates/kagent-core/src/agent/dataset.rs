//! Local admission checks for the registered two-group comparison.
//! The subject identifiers stay in memory and never appear in reports.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Quality {
    pub samples: usize,
    pub subjects: usize,
    pub features: usize,
    pub groups: usize,
    pub group_sizes: [usize; 2],
    pub batches: usize,
    #[serde(skip)]
    ids: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Independence {
    Unknown,
    Overlap,
    Disjoint,
}

impl Quality {
    /// Only compare subject keys when the registry is explicitly shared.
    /// Disjoint keys alone do not demonstrate an independent replication.
    pub fn compare(
        &self,
        namespace: Option<&str>,
        other: &Quality,
        other_namespace: Option<&str>,
    ) -> Independence {
        if namespace.is_none_or(|n| n.trim().is_empty()) || namespace != other_namespace {
            Independence::Unknown
        } else if self.ids.is_disjoint(&other.ids) {
            Independence::Disjoint
        } else {
            Independence::Overlap
        }
    }
}

type Check<T> = Result<T, &'static str>;

/// Deliberately small unquoted CSV dialect for admission. Unsupported data
/// requires another reader, never a guessed field boundary.
fn fields(line: &str) -> Check<Vec<&str>> {
    if line.contains('"') {
        return Err("自动检查暂不支持带引号的 CSV 字段");
    }
    let values: Vec<_> = line.split(',').take(4098).collect();
    if values.len() > 4097
        || values.iter().any(|s| {
            s.trim() != *s
                || s.is_empty()
                || s.len() > 512
                || s.chars().any(char::is_control)
                || matches!(
                    s.to_ascii_lowercase().as_str(),
                    "na" | "n/a" | "null" | "nan"
                )
        })
    {
        return Err("有缺失值、前后空白、控制字符或字段超出限制");
    }
    Ok(values)
}

fn table(bytes: &[u8]) -> Check<(Vec<&str>, std::str::Lines<'_>)> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("单表超过 4 MiB");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "表格需要 UTF-8 编码")?;
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let header = fields(lines.next().ok_or("缺少表头")?)?;
    if header.iter().collect::<BTreeSet<_>>().len() != header.len() {
        return Err("表头有重名列");
    }
    Ok((header, lines))
}

pub fn assess(samples: &[u8], matrix: &[u8]) -> Check<Quality> {
    let (header, rows) = table(samples)?;
    let column = |name: &str| {
        header
            .iter()
            .position(|s| *s == name)
            .ok_or("样本表需要 sample_id、subject_id、group、batch、unit")
    };
    let (sid, pid, group, batch, unit) = (
        column("sample_id")?,
        column("subject_id")?,
        column("group")?,
        column("batch")?,
        column("unit")?,
    );
    let mut units = BTreeSet::new();
    let mut subjects = BTreeSet::new();
    let mut samples = BTreeSet::new();
    let mut groups = BTreeMap::new();
    let mut batches = BTreeMap::<_, BTreeMap<_, usize>>::new();
    for row in rows {
        if samples.len() >= 4096 {
            return Err("样本数超过 4096");
        }
        let values = fields(row)?;
        if values.len() != header.len() {
            return Err("样本表列数不一致");
        }
        if !samples.insert(values[sid]) {
            return Err("sample_id 重复");
        }
        if !subjects.insert(values[pid].to_owned()) {
            return Err("subject_id 重复，配对或技术重复不能当作独立样本");
        }
        if values[unit].chars().count() > 128 || values[group].chars().count() > 128 {
            return Err("组名或单位过长");
        }
        units.insert(values[unit]);
        *groups.entry(values[group]).or_insert(0usize) += 1;
        *batches
            .entry(values[batch])
            .or_default()
            .entry(values[group])
            .or_default() += 1;
    }
    if units.len() != 1 {
        return Err("单位缺失或不一致");
    }
    if groups.len() != 2 || groups.values().any(|n| *n < 2) {
        return Err("需要两组且每组至少两个独立个体");
    }
    let sizes = [
        *groups.first_key_value().unwrap().1,
        *groups.last_key_value().unwrap().1,
    ];
    for batch in batches.values() {
        if batch.len() != 2 {
            return Err("分组与批次未充分交叉，至少一个批次仅有一组");
        }
        if batch.first_key_value().unwrap().1 * sizes[1]
            != batch.last_key_value().unwrap().1 * sizes[0]
        {
            return Err("两组的批次比例不一致，无法直接比较");
        }
    }
    let (columns, rows) = table(matrix)?;
    if columns[0] != "feature_id"
        || columns[1..].iter().copied().collect::<BTreeSet<_>>() != samples
    {
        return Err("矩阵首列应为 feature_id，其他列必须逐一匹配 sample_id");
    }
    let mut features = BTreeSet::new();
    for row in rows {
        let values = fields(row)?;
        if values.len() != columns.len() {
            return Err("矩阵列数不一致");
        }
        if !values[0].starts_with(char::is_alphanumeric)
            || values[0].chars().count() > 128
            || !features.insert(values[0])
        {
            return Err("feature_id 无效或重复");
        }
        if features.len() > 16 {
            return Err("本版注册比较仅支持 1 至 16 项特征");
        }
        if values[1..]
            .iter()
            .any(|s| !s.parse::<f64>().is_ok_and(f64::is_finite))
        {
            return Err("矩阵包含非数值或非有限值");
        }
    }
    if features.is_empty() {
        return Err("矩阵没有特征行");
    }
    Ok(Quality {
        samples: samples.len(),
        subjects: subjects.len(),
        features: features.len(),
        groups: groups.len(),
        group_sizes: sizes,
        batches: batches.len(),
        ids: subjects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const S:&str="sample_id,subject_id,group,batch,unit\ns1,p1,A,X,mm\ns2,p2,B,X,mm\ns3,p3,A,Y,mm\ns4,p4,B,Y,mm\n";
    const M: &str = "feature_id,s4,s2,s3,s1\nHeight,4,3,2,1\n";
    #[test]
    fn admission_rejects_design_gaps_and_bad_numbers() {
        for invalid in [
            S.replace("p2", "p1"),
            S.replace("s2", "s1"),
            S.replacen(",mm", ",m", 1),
            S.replace(",B,X", ",B,Y"),
            S.replace(",p3,", ",,"),
            S.replace("batch", "site"),
        ] {
            assert!(assess(invalid.as_bytes(), M.as_bytes()).is_err());
        }
        for invalid in [
            M.replace("s1", "s2"),
            M.replace("s3", "s5"),
            M.replace(",3,", ",NaN,"),
            M.replace(",4,", ",Inf,"),
            M.replace("1\n", "1\nHeight,1,2,3,4"),
        ] {
            assert!(assess(S.as_bytes(), invalid.as_bytes()).is_err());
        }
        let unbalanced = format!("{S}s5,p5,B,X,mm\n");
        assert!(assess(
            unbalanced.as_bytes(),
            b"feature_id,s1,s2,s3,s4,s5\nHeight,1,2,3,4,5"
        )
        .unwrap_err()
        .contains("比例"));
    }
    #[test]
    fn only_declared_shared_registry_makes_subject_keys_comparable() {
        let a = assess(S.as_bytes(), M.as_bytes()).unwrap();
        let b = assess(S.replace(",p", ",z").as_bytes(), M.as_bytes()).unwrap();
        assert_eq!(a.compare(None, &a, None), Independence::Unknown);
        assert_eq!(a.compare(Some("a"), &b, Some("b")), Independence::Unknown);
        assert_eq!(a.compare(Some("a"), &b, Some("a")), Independence::Disjoint);
        assert_eq!(a.compare(Some("a"), &a, Some("a")), Independence::Overlap);
        assert!(!serde_json::to_string(&a).unwrap().contains("p1"));
    }
}
