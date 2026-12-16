//! Read a bounded set of local, ordinary project files. No file contents,
//! subject keys or names from the manifest are ever used as search terms.
use crate::{models, projects::extensions::open_regular, research::doi};
use kagent_core::agent::{
    dataset::{assess, Independence, Quality},
    research::valid_folder_name,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    datasets: Vec<Spec>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    title: String,
    matrix: String,
    samples: String,
    namespace: Option<String>,
    version: Option<String>,
    license: Option<String>,
    doi: Option<String>,
    matrix_sha256: Option<String>,
    samples_sha256: Option<String>,
}

type Check<T> = Result<T, &'static str>;

fn read(root: &Path, name: &str, limit: u64) -> Check<Option<Vec<u8>>> {
    if !valid_folder_name(name) || name.len() > 200 {
        return Err("文件名无效，仅支持项目根目录的普通文件");
    }
    let path = root.join(name);
    let metadata = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("本地文件不可访问"),
        Ok(value) => value,
    };
    if metadata.len() > limit {
        return Err("文件超过大小限制");
    }
    let file = open_regular(&path, &metadata, "数据文件")
        .map_err(|_| "文件必须是可读且无链接的普通文件")?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "本地文件读取失败")?;
    if bytes.len() as u64 != metadata.len() {
        return Err("读取时文件发生变化");
    }
    Ok(Some(bytes))
}

fn inspect(root: &Path, spec: &Spec, entry: &mut Value) -> Check<Quality> {
    if spec.matrix.eq_ignore_ascii_case(&spec.samples) {
        return Err("矩阵与样本表必须分开");
    }
    let load = |name: &str, pin: &Option<String>| {
        if !name.to_ascii_lowercase().ends_with(".csv") {
            return Err("仅支持 CSV 文件");
        }
        let bytes = read(root, name, 4 * 1024 * 1024)?.ok_or("样本表或矩阵缺失")?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        if pin.as_ref().is_some_and(|v| !v.eq_ignore_ascii_case(&hash)) {
            return Err("文件摘要与项目清单不符");
        }
        Ok((bytes, hash))
    };
    let (matrix, mhash) = load(&spec.matrix, &spec.matrix_sha256)?;
    let (samples, shash) = load(&spec.samples, &spec.samples_sha256)?;
    entry["matrix_sha256"] = json!(mhash);
    entry["samples_sha256"] = json!(shash);
    entry["matrix"] = json!(spec.matrix);
    entry["samples"] = json!(spec.samples);
    entry["pinned"] = json!(spec.matrix_sha256.is_some() && spec.samples_sha256.is_some());
    if let Some(id) = &spec.doi {
        let url = doi::resolver_url(id).ok_or("清单中的 DOI 无效")?;
        entry["url"] = json!(url.as_str());
        entry["identifiers"] = json!([url.as_str().to_ascii_lowercase()]);
    }
    assess(&samples, &matrix)
}

fn catalog(root: &Path) -> Check<Vec<Spec>> {
    if let Some(bytes) = read(root, "datasets.json", 65536)? {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let value: Catalog = serde_json::from_slice(bytes).map_err(|_| "datasets.json 格式无效")?;
        if value.datasets.len() > 8 {
            return Err("datasets.json 最多支持 8 对文件");
        }
        return Ok(value.datasets);
    }
    if !["matrix.csv", "samples.csv"]
        .iter()
        .any(|name| fs::symlink_metadata(root.join(name)).is_ok())
    {
        return Ok(vec![]);
    }
    Ok(vec![Spec {
        title: "matrix.csv + samples.csv".into(),
        matrix: "matrix.csv".into(),
        samples: "samples.csv".into(),
        namespace: None,
        version: None,
        license: None,
        doi: None,
        matrix_sha256: None,
        samples_sha256: None,
    }])
}

fn clean(spec: &Spec) -> bool {
    [&spec.title, &spec.matrix, &spec.samples]
        .into_iter()
        .chain(
            [&spec.namespace, &spec.license, &spec.version, &spec.doi]
                .into_iter()
                .flatten(),
        )
        .all(|text| {
            !text.trim().is_empty()
                && text.trim() == text
                && text.len() <= 256
                && !text.chars().any(char::is_control)
                && !models::contains_provider_key(text)
        })
}

pub(super) fn collect(root: &Path) -> Check<Vec<Value>> {
    if !root.is_absolute() {
        return Err("无法核验项目根目录");
    }
    #[cfg(windows)]
    let _guard =
        crate::research::local::hold_local_directories(root).map_err(|_| "无法核验项目本地目录")?;
    #[cfg(not(windows))]
    if root
        .ancestors()
        .any(|p| !fs::symlink_metadata(p).is_ok_and(|meta| meta.is_dir()))
    {
        return Err("本地目录不能经过链接");
    }
    let specs = catalog(root)?;
    let mut results = Vec::new();
    let mut checks = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        let mut entry = json!({
            "title":format!("本地候选 {}",index+1),"databases":["local"],"lanes":["dataset"],"url":null,
            "identifiers":[],"access":"local","eligibility":"blocked","independence":"unknown",
            "reasons":[],"manifest_index":index+1
        });
        let status = if clean(spec) {
            entry["title"] = json!(spec.title);
            entry["version"] = json!(spec.version);
            entry["license"] = json!(spec.license);
            inspect(root, spec, &mut entry)
        } else {
            Err("清单中含凭据或无效字段")
        };
        match status {
            Ok(quality) => {
                entry["quality"] = json!(quality);
                entry["eligibility"] = json!("exploratory");
                entry["reasons"] =
                    json!(["已核对本地两组比较所需的字段与批次，研究适用性和独立验证仍待核实"]);
                checks.push(Some(quality));
            }
            Err(reason) => {
                entry["reasons"] = json!([reason]);
                checks.push(None);
            }
        }
        results.push(entry);
    }
    for (i, result) in results.iter_mut().enumerate() {
        let Some(a) = checks[i].as_ref() else {
            continue;
        };
        let mut pairs = Vec::new();
        for (j, b) in checks.iter().enumerate() {
            if i == j {
                continue;
            }
            let state = b.as_ref().map_or(Independence::Unknown, |b| {
                a.compare(
                    specs[i].namespace.as_deref(),
                    b,
                    specs[j].namespace.as_deref(),
                )
            });
            pairs.push((j + 1, state));
        }
        let state = if pairs.iter().any(|(_, s)| *s == Independence::Overlap) {
            result["reasons"]
                .as_array_mut()
                .unwrap()
                .push(json!("与本地其他候选有重复个体"));
            Independence::Overlap
        } else if !pairs.is_empty() && pairs.iter().all(|(_, s)| *s == Independence::Disjoint) {
            Independence::Disjoint
        } else {
            Independence::Unknown
        };
        result["independence"] = json!(state);
        result["subject_comparisons"] = json!(pairs
            .into_iter()
            .map(|(index, state)| json!({"manifest_index":index,"subject_keys":state}))
            .collect::<Vec<_>>());
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    const S:&str="sample_id,subject_id,group,batch,unit\ns1,secret1,A,X,mm\ns2,secret2,B,X,mm\ns3,secret3,A,Y,mm\ns4,secret4,B,Y,mm\n";
    const M: &str = "feature_id,s1,s2,s3,s4\nHeight,1,2,3,4\n";
    #[test]
    fn plain_inputs_are_checked_and_never_disclose_subject_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("matrix.csv"), M).unwrap();
        assert_eq!(collect(root).unwrap()[0]["eligibility"], "blocked");
        fs::write(root.join("samples.csv"), S).unwrap();
        let results = collect(root).unwrap();
        assert_eq!(results[0]["eligibility"], "exploratory");
        assert_eq!(results[0]["quality"]["subjects"], 4);
        assert_eq!(
            results[0]["matrix_sha256"],
            format!("{:x}", Sha256::digest(M))
        );
        assert!(!json!(results).to_string().contains("secret1"));
    }

    #[test]
    fn one_bad_candidate_does_not_hide_overlap_or_allow_paths_and_replaced_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("matrix.csv"), M).unwrap();
        fs::write(root.join("samples.csv"), S).unwrap();
        let mut row = json!({"matrix":"matrix.csv","samples":"samples.csv","title":"fixture","namespace":"sites"});
        let mut rows = vec![row.clone(), row.clone()];
        row["matrix_sha256"] = json!("0".repeat(64));
        rows.push(row.clone());
        row["matrix"] = json!("../outside.csv");
        rows.push(row);
        fs::write(
            root.join("datasets.json"),
            json!({"datasets":rows}).to_string(),
        )
        .unwrap();
        let result = collect(root).unwrap();
        assert_eq!(result[0]["independence"], "overlap");
        assert_eq!(result[1]["independence"], "overlap");
        assert_eq!(result[2]["eligibility"], "blocked");
        assert_eq!(result[3]["eligibility"], "blocked");
        assert!(!json!(result).to_string().contains("outside"));
    }
}
