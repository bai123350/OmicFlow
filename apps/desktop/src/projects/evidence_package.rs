//! A report links to the exact offline evidence snapshot captured with it.
use sha2::{Digest, Sha256};
use std::fmt::Write;

#[derive(Clone, Debug)]
pub(crate) struct FrozenReport {
    pub markdown: String,
    /// None for reports issued before evidence packages were recorded.
    pub package: Option<String>,
}

pub(crate) struct EvidenceSection {
    pub title: String,
    pub text: String,
}

pub(crate) struct FileFingerprint {
    pub label: String,
    pub sha256: String,
}

pub(crate) fn package_digest(html: &str) -> String {
    format!("{:x}", Sha256::digest(html.as_bytes()))
}

pub(crate) fn package_name(digest: &str) -> String {
    format!("evidence-{digest}.html")
}

pub(crate) fn validate_package_link(markdown: &str, html: &str) -> Result<String, String> {
    let digest = package_digest(html);
    if !markdown.ends_with(&format!("(./{})\n", package_name(&digest))) {
        return Err("证据包与冻结的报告链接不匹配。".into());
    }
    Ok(digest)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl FrozenReport {
    pub(crate) fn new(
        mut markdown: String,
        sections: Vec<EvidenceSection>,
        files: Vec<FileFingerprint>,
    ) -> Self {
        let title = markdown
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("# "))
            .unwrap_or("科研报告");
        let mut snapshot = format!("<h1>{} · 离线证据包</h1>\n", escape(title));
        for section in sections {
            writeln!(
                snapshot,
                "<section><h2>{}</h2><pre>{}</pre></section>",
                escape(&section.title),
                escape(&section.text)
            )
            .unwrap();
        }
        let mut options = String::new();
        for file in files {
            if file.sha256.len() == 64 && file.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                writeln!(
                    options,
                    "<option value=\"{}\">{}</option>",
                    file.sha256.to_ascii_lowercase(),
                    escape(&file.label)
                )
                .unwrap();
            }
        }
        if !options.is_empty() {
            write!(snapshot, r#"<fieldset id="file-check"><legend>核对当前文件</legend>
<label>报告记录的文件<select id="recorded-file">{options}</select></label>
<p>导出时的 SHA-256 <code id="recorded-hash"></code></p>
<label>选择当前文件或其本机副本<input id="local-file" type="file"></label>
<label>或粘贴当前文件的 SHA-256<input id="observed-hash" type="text" spellcheck="false" autocomplete="off"></label>
<output id="comparison" aria-live="polite"></output></fieldset>"#).unwrap();
        }
        write!(
            snapshot,
            "<details><summary>导出时的报告正文</summary><pre>{}</pre></details>",
            escape(&markdown)
        )
        .unwrap();
        let (header, footer) = include_str!("evidence-viewer.html")
            .split_once("<!-- SNAPSHOT -->")
            .expect("evidence viewer snapshot slot");
        let html = format!("{header}{snapshot}{footer}");
        let name = package_name(&package_digest(&html));
        write!(markdown, "\n\n[打开本报告的离线证据包](./{name})\n").unwrap();
        Self {
            markdown,
            package: Some(html),
        }
    }
}
