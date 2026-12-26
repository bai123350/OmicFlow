//! Public screening list and shared, spreadsheet-safe serialization.
use super::*;

// Every cell is quoted. Prefix formula-like strings (including those that
// begin with whitespace), while keeping signed measurements numeric.
pub(in crate::storage::studies) fn csv(value: &str) -> String {
    let first = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let guard = if first.starts_with(['=', '-', '+', '@', '＝', '＋', '－', '＠'])
        && !first.parse::<f64>().is_ok_and(f64::is_finite)
    {
        "'"
    } else {
        ""
    };
    format!("\"{guard}{}\"", value.replace('"', "\"\""))
}

pub(in crate::storage::studies) fn private(value: &str) -> bool {
    value.to_ascii_lowercase().contains("file://")
        || value.contains(":\\")
        || value.contains("\\\\")
        || value
            .as_bytes()
            .windows(4)
            .any(|w| w[0].is_ascii_alphabetic() && w[1..3] == *b":/" && w[3] != b'/')
        || value
            .split(|c: char| c.is_whitespace() || "('【[\"=<，：".contains(c))
            .any(|s| {
                s.starts_with("~/")
                    || s.starts_with("../")
                    || s.strip_prefix('/').is_some_and(|p| p.contains('/'))
            })
}

pub(in crate::storage::studies) fn key(id: &str) -> String {
    let sha = format!("{:x}", Sha256::digest(id.as_bytes()));
    format!("omicflow{}", &sha[..24])
}

pub(in crate::storage::studies) fn record(
    out: &mut String,
    values: &[String],
) -> Result<(), String> {
    for (n, value) in values.iter().enumerate() {
        if private(value) {
            return Err("导出内容可能含有本地路径，请检查标题、筛选条件、理由或选定字段。".into());
        }
        if n != 0 {
            out.push(',')
        }
        out.push_str(&csv(value));
    }
    out.push_str("\r\n");
    if out.len() > 32 * 1024 * 1024 {
        return Err("导出内容超过 32 MiB，请缩小范围。".into());
    }
    Ok(())
}

fn decision(d: Decision) -> String {
    match d {
        Decision::Include => "include",
        Decision::Exclude => "exclude",
        Decision::Review => "review",
        Decision::Pending => "pending",
    }
    .to_owned()
}

fn identifiers(p: &Paper) -> String {
    p.urls
        .iter()
        .filter_map(|url| {
            if let Some(pmid) = crate::research::pubmed::id_from_url(url) {
                return Some(format!("PMID:{pmid}"));
            }
            if url.contains(['?', '#']) {
                return None;
            }
            if let Some(doi) = url.strip_prefix("https://doi.org/") {
                crate::research::doi::resolver_url(doi)?;
                return Some(format!("DOI:{doi}"));
            }
            crate::research::sources::citation_url(url).map(|v| v.to_string())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(" | ")
}

pub(super) fn export(cycle: &Round, rows: Vec<Row>) -> Result<String, String> {
    let mut output = String::from("\u{feff}");
    record(
        &mut output,
        &[
            "study",
            "round",
            "inclusion_criteria",
            "exclusion_criteria",
            "citation_key",
            "title",
            "identifiers",
            "versions",
            "suggestion",
            "suggestion_reason",
            "decision",
            "human_reason",
            "decided_at",
            "decision_count",
            "blocked",
            "zotero_key",
        ]
        .map(str::to_owned),
    )?;
    let keys = CredentialSnapshot::read();
    for row in rows {
        let versions = row
            .paper
            .sources
            .iter()
            .map(|s| {
                format!(
                    "v{} / {} / {} / {}{}",
                    s.version,
                    s.database,
                    s.level,
                    s.digest,
                    if s.blocked { " [review]" } else { "" }
                )
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(" | ");
        let last = row.history.first();
        let values = vec![
            cycle.study.to_string(),
            cycle.round.to_string(),
            cycle.include.clone(),
            cycle.exclude.clone(),
            key(&row.paper.id),
            row.paper.title.clone(),
            identifiers(&row.paper),
            versions,
            decision(row.suggestion),
            row.reason,
            decision(row.decision),
            last.map(|h| h.reason.trim().to_string())
                .unwrap_or_default(),
            last.map(|h| h.created.clone()).unwrap_or_default(),
            row.history.len().to_string(),
            row.blocked.to_string(),
            row.paper
                .zotero_key
                .filter(|_| !row.blocked)
                .unwrap_or_default(),
        ];
        if values.iter().any(|v| keys.contains_key(v)) {
            return Err("筛选清单含已配置的模型密钥，已停止导出。".into());
        }
        record(&mut output, &values)?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_exports_screen_paths_and_escape_formula_like_labels() {
        assert_eq!(csv("=SUM(1,2)"), "\"'=SUM(1,2)\"");
        assert_eq!(csv(" +1+2"), "\"' +1+2\"");
        assert_eq!(csv("numbers \"quoted\""), "\"numbers \"\"quoted\"\"\"");
        assert_eq!(csv("-12.5"), "\"-12.5\"");
        assert_eq!(csv("+3.0e-6"), "\"+3.0e-6\"");
        assert!(private(r"Open C:\private\original.md"));
        assert!(private("File /home/owner/study.pdf"));
        assert!(private("file:///Users/owner/file"));
        assert!(!private("Temperature drop 1.2 °C/km"));
    }
}
