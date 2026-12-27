//! CSV omits notes and full passages. A short quote needs a separate opt-in.
//! Only selected fields are serialized, including each field's provenance.
use super::*;

pub(super) struct Export {
    pub csv: String,
    pub bib: String,
}

pub(super) use super::screening::export::key;
use super::screening::export::{private, record};

fn cite(paper: &Paper, pending: bool) -> String {
    let mut entry = format!(
        "@misc{{{},\n  title = {{{}}}",
        key(&paper.id),
        text::bib(&paper.title)
    );
    if let Some(doi) = paper
        .urls
        .iter()
        .filter_map(|url| url.strip_prefix("https://doi.org/"))
        .find(|doi| crate::research::doi::resolver_url(doi).is_some() && !doi.contains(['?', '#']))
    {
        entry.push_str(&format!(",\n  doi = {{{}}}", text::bib(doi)));
    } else if let Some(pmid) = paper
        .urls
        .iter()
        .find_map(|url| crate::research::pubmed::id_from_url(url))
    {
        entry.push_str(&format!(
            ",\n  url = {{https://pubmed.ncbi.nlm.nih.gov/{pmid}/}}"
        ));
    }
    if pending {
        entry.push_str(",\n  note = {pending review}")
    } else if let Some(alias) = &paper.zotero_key {
        // BibLaTeX can resolve this alias without renumbering existing citations.
        entry.push_str(&format!(",\n  ids = {{{alias}}}"));
    }
    entry.push_str("\n}\n\n");
    entry
}

fn status(c: Option<&Cell>, blocked: bool) -> &'static str {
    if blocked || c.is_some_and(|v| v.stale) {
        return "stale";
    }
    match c.map(|v| v.entry.value.state) {
        Some(Status::Reported) => "reported",
        Some(Status::NotReported) => "not_reported",
        Some(Status::Conflict) => "conflict",
        Some(Status::Unread) | None => "unread",
    }
}

fn add_cell(row: &mut Vec<String>, cell: Option<&Cell>, blocked: bool, quotes: bool) {
    let state = status(cell, blocked);
    row.push(state.into());
    let Some(c) = cell else {
        row.resize(row.len() + 15 + usize::from(quotes), String::new());
        return;
    };
    let e = &c.entry;
    let v = &e.value;
    let active = state != "stale";
    let visible = |s: &str| if active { s.to_owned() } else { String::new() };
    row.extend([
        visible(&v.raw),
        visible(&c.raw_unit),
        visible(&v.normalized),
        visible(&v.unit),
        (active && v.confirmed).to_string(),
        c.revision.to_string(),
        v.version.map(|n| n.to_string()).unwrap_or_default(),
        e.digest.clone(),
        if private(&v.locator) {
            format!("sha256:{:x}", Sha256::digest(v.locator.as_bytes()))
        } else {
            v.locator.clone()
        },
        e.page.map(|n| n.to_string()).unwrap_or_default(),
    ]);
    if let Some(pdf) = v.pdf.as_ref().filter(|_| active) {
        row.extend([
            pdf.sha256.clone(),
            pdf.page.to_string(),
            pdf.bounds.map(|n| n.to_string()).join(" "),
            pdf.ocr
                .as_ref()
                .map(|o| o.engine.clone())
                .unwrap_or_default(),
            pdf.ocr
                .as_ref()
                .map(|o| o.language.clone())
                .unwrap_or_default(),
        ]);
    } else {
        row.resize(row.len() + 5, String::new());
    }
    if quotes {
        row.push(visible(&v.quote))
    }
}

pub(super) fn render(
    table: &Table<'_>,
    papers: &Batch,
    fields: &[String],
    quotes: bool,
) -> Result<Export, String> {
    let mut seen = BTreeSet::new();
    if fields.is_empty()
        || fields
            .iter()
            .any(|name| !seen.insert(name) || !table.fields.contains(name))
    {
        return Err("请选择证据表中已有且不重复的字段。".into());
    }
    if papers.is_empty() {
        return Err("请先在文献筛选页确认纳入论文。".into());
    }
    let mut csv = String::from("\u{feff}");
    let mut bib = String::new();
    let mut header = vec!["citation_key".into(), "title".into(), "condition".into()];
    for name in fields {
        for col in [
            "status",
            "raw",
            "raw_unit",
            "normalized",
            "unit",
            "confirmed",
            "edit",
            "version",
            "digest",
            "locator",
            "page",
            "pdf_sha256",
            "pdf_page",
            "pdf_bounds_ppm",
            "pdf_ocr_engine",
            "pdf_ocr_language",
        ] {
            header.push(format!("{name}.{col}"));
        }
        if quotes {
            header.push(format!("{name}.quote"))
        }
    }
    header.push("zotero_key".into());
    record(&mut csv, &header)?;
    for (paper, blocked) in papers {
        let pending = *blocked
            || table.rows(&paper.id).any(|(_, values)| {
                fields.iter().any(|field| {
                    values
                        .get(field)
                        .and_then(|h| h.last())
                        .is_some_and(|c| c.stale)
                })
            });
        for (condition, values) in table.rows(&paper.id) {
            let mut row = vec![key(&paper.id), paper.title.clone(), condition.into()];
            for field in fields {
                let cell = values.get(field).and_then(|history| history.last());
                add_cell(&mut row, cell, *blocked, quotes);
            }
            row.push(
                paper
                    .zotero_key
                    .clone()
                    .filter(|_| !pending)
                    .unwrap_or_default(),
            );
            record(&mut csv, &row)?;
        }
        bib.push_str(&cite(paper, pending));
    }
    let keys = CredentialSnapshot::read();
    if keys.contains_key(&csv) || keys.contains_key(&bib) {
        return Err("导出内容含已配置的模型密钥。".into());
    }
    Ok(Export { csv, bib })
}
