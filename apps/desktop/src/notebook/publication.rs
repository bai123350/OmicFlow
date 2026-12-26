//! Only successful, current output parts can be newly published. The stable
//! selection contains no code, kernel state, host, path or cell position.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};

const INVALID: &str = "笔记输出快照格式或摘要不符。";
const CHANGED: &str = "笔记输出已变化、过期或不属于当前会话，请重新选择。";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
enum Part {
    Png,
    Text,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    session: i64,
    language: Language,
    revision: i64,
    cell_id: String,
    count: u32,
    part: Part,
    sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub(crate) selection: Selection,
    content: String,
}

fn bytes(part: Part, content: &str) -> Result<Vec<u8>, String> {
    match part {
        Part::Text
            if content.len() <= kernel::MAX_TEXT
                && !content.trim().is_empty()
                && !content.contains('\0') =>
        {
            Ok(content.as_bytes().to_vec())
        }
        Part::Png if content.len() <= kernel::MAX_PNG.div_ceil(3) * 4 => {
            let data = STANDARD.decode(content).map_err(|_| INVALID)?;
            if data.len() > kernel::MAX_PNG {
                return Err(INVALID.into());
            }
            let reader = png::Decoder::new(std::io::Cursor::new(&data))
                .read_info()
                .map_err(|_| INVALID)?;
            let (w, h) = reader.info().size();
            if !(1..=4096).contains(&w)
                || !(1..=4096).contains(&h)
                || reader.info().animation_control.is_some()
            {
                return Err(INVALID.into());
            }
            // The picker hashes many outputs. Decompress only the selected
            // image, on preview, save and import, one scanline at a time.
            Ok(data)
        }
        _ => Err(INVALID.into()),
    }
}

impl Snapshot {
    pub(crate) fn verify(&self, kind: &str) -> Result<(), String> {
        let s = &self.selection;
        let data = bytes(s.part, &self.content)?;
        if s.revision <= 0
            || s.session <= 0
            || s.count == 0
            || Uuid::parse_str(&s.cell_id).is_err()
            || !matches!(
                (s.part, kind),
                (Part::Png, "figure") | (Part::Text, "table")
            )
            || format!("{:x}", Sha256::digest(&data)) != s.sha256
        {
            return Err(INVALID.into());
        }
        if s.part == Part::Png {
            let mut reader = png::Decoder::new(std::io::Cursor::new(&data))
                .read_info()
                .map_err(|_| INVALID)?;
            while reader.next_row().map_err(|_| INVALID)?.is_some() {}
            reader.finish().map_err(|_| INVALID)?;
        }
        Ok(())
    }
    pub(crate) fn file(&self) -> Result<(Vec<u8>, &'static str), String> {
        let part = self.selection.part;
        Ok((
            bytes(part, &self.content)?,
            match part {
                Part::Png => "png",
                Part::Text => "txt",
            },
        ))
    }
    pub(crate) fn markdown(&self) -> String {
        let s = &self.selection;
        let mut out = format!(
            "\n分析笔记 {} v{} · 单元 {} · 第 {} 次执行 · SHA-256 {}\n\n",
            s.language.name(),
            s.revision,
            s.cell_id,
            s.count,
            s.sha256
        );
        match s.part {
            Part::Png => out.push_str(&format!("![笔记图](OmicFlow-output-{}.png)\n", s.sha256)),
            Part::Text => {
                out.push_str(&format!(
                    "[原始文本表](OmicFlow-output-{}.txt)\n\n",
                    s.sha256
                ));
                // Indented Markdown code blocks preserve fixed-width and TSV
                // columns and cannot be closed with a malicious fence.
                for line in self
                    .content
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .lines()
                {
                    out.push_str("    ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        out
    }
}

fn visit(
    conn: &Connection,
    project: &str,
    session: i64,
    mut on_part: impl FnMut(Selection, &str),
) -> Result<(), String> {
    let keys = models::CredentialSnapshot::read();
    for language in [Language::Python, Language::R] {
        let record = load(
            conn,
            &Key {
                project: project.into(),
                session,
                language,
            },
        )?;
        record.book.check_keys(&keys)?;
        for cell in record.book.cells {
            let Some(output) = cell.output.filter(|o| o.ok && !cell.stale) else {
                continue;
            };
            for (part, value) in [
                (Part::Text, Some(output.text.as_str())),
                (Part::Png, output.image.as_deref()),
            ] {
                let Some(content) = value.filter(|v| !v.trim().is_empty()) else {
                    continue;
                };
                let data = bytes(part, content)?;
                on_part(
                    Selection {
                        session,
                        language,
                        revision: record.revision,
                        cell_id: cell.id.clone(),
                        count: output.count,
                        part,
                        sha256: format!("{:x}", Sha256::digest(data)),
                    },
                    content,
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn choices(
    conn: &Connection,
    project: &str,
    session: i64,
) -> Result<Vec<Selection>, String> {
    let mut list = Vec::new();
    visit(conn, project, session, |s, _| list.push(s))?;
    Ok(list)
}

pub(crate) fn preview(
    conn: &Connection,
    project: &str,
    session: i64,
    selection: Selection,
) -> Result<Snapshot, String> {
    let mut selected = None;
    visit(conn, project, session, |s, content| {
        if selection == s {
            selected = Some(Snapshot {
                selection: s,
                content: content.into(),
            });
        }
    })?;
    let selected = selected.ok_or(CHANGED)?;
    selected.verify(match selected.selection.part {
        Part::Png => "figure",
        Part::Text => "table",
    })?;
    Ok(selected)
}

pub(crate) fn authorize(
    conn: &Connection,
    project: &str,
    session: i64,
    mut wanted: HashSet<Selection>,
) -> Result<(), String> {
    if wanted.is_empty() {
        return Ok(());
    }
    visit(conn, project, session, |s, _| {
        wanted.remove(&s);
    })?;
    if !wanted.is_empty() {
        return Err(CHANGED.into());
    }
    Ok(())
}
