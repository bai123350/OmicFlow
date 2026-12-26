//! Resolve all IPC locators against this project's verified local archive.
//! Only the bounded, displayed text excerpt is eligible for transmission.
use super::*;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub(super) struct Passage {
    pub key: String,
    pub title: String,
    pub text: String,
    pub version: i64,
    pub digest: String,
    pub kind: String,
    pub clipped: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Packet {
    pub claim: String,
    pub chapter: Option<Passage>,
    pub evidence: Vec<Passage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    pub claim: String,
    pub chapter: Option<String>,
    pub evidence: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Library {
    chapters: Vec<Passage>,
    sources: Vec<Passage>,
}

impl Library {
    pub fn packet(&self, target: Target) -> Result<Packet, String> {
        let claim = target.claim.trim().to_string();
        if !valid(&claim, 1600)
            || !claim.chars().any(char::is_alphanumeric)
            || target.evidence.len() > 4
        {
            return Err("请填写 1 至 1600 字待审内容，最多选 4 份材料。".into());
        }
        let chapter = target
            .chapter
            .map(|key| {
                self.chapters
                    .iter()
                    .find(|p| p.key == key && matches_quote(&p.text, &claim))
                    .cloned()
                    .ok_or("待审内容须逐字来自所选章节。")
            })
            .transpose()?;
        let mut evidence = vec![];
        for key in target.evidence {
            let item = self.sources.iter().find(|p| p.key == key).ok_or(STALE)?;
            if evidence.contains(item) {
                return Err("请勿重复选择同一份材料。".into());
            }
            evidence.push(item.clone());
        }
        if chapter.is_none() && evidence.is_empty() {
            return Err("请选取稿件段落或至少一份课题依据。".into());
        }
        Ok(Packet {
            claim,
            chapter,
            evidence,
        })
    }

    pub fn current(&self, packet: &Packet) -> bool {
        packet
            .chapter
            .as_ref()
            .is_none_or(|p| self.chapters.contains(p))
            && packet.evidence.iter().all(|p| self.sources.contains(p))
    }
}

pub(super) fn matches_quote(text: &str, quote: &str) -> bool {
    quote.chars().any(char::is_alphanumeric)
        && models::contains_paper_quote(text, quote)
        && matrix::text::supports(text, quote, quote)
}

pub(super) fn clip(text: &str, max: usize) -> (String, bool) {
    let mut part: String = text.chars().take(max).collect();
    let clipped = part.len() < text.len();
    // A clipped measurement could otherwise be validated as a smaller number
    // by every subsequent reviewer, including the model.
    if clipped && !matrix::text::supports(text, &part, &part) {
        let n = part
            .trim_end_matches(|c: char| c.is_ascii_digit() || "+-−.,eE".contains(c))
            .len();
        part.truncate(n);
    }
    (part, clipped)
}

pub(super) fn library(c: &Connection, project: &str, study: i64) -> Result<Library, String> {
    manuscripts::ensure(c)?;
    let rev = manuscripts::latest(c, project)?;
    let mut chapters = vec![];
    if rev > 0 {
        let (draft, hash, _) = manuscripts::load(c, project, rev)?;
        for (pos, s) in json!(draft)["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let (text, clipped) = clip(s["text"].as_str().unwrap_or_default(), 1600);
            if !text.trim().is_empty() {
                chapters.push(Passage {
                    key: format!("m{rev}.{}", pos + 1),
                    version: rev,
                    digest: hash.clone(),
                    kind: "chapter".into(),
                    title: clip(s["heading"].as_str().unwrap_or_default(), 140).0,
                    text,
                    clipped,
                });
            }
        }
    }
    let mut q = c
        .prepare(
            "SELECT id,kind,digest,body FROM desktop_study_versions
        WHERE study=?1 AND project=?2 AND kind IN ('analysis','literature','discovery')
        AND length(body)<=2097152 ORDER BY id DESC LIMIT 100",
        )
        .map_err(db)?;
    let mut rows = q.query(params![study, project]).map_err(db)?;
    let mut checks = vec![];
    let mut all = vec![];
    let mut bytes = 0;
    while let Some(row) = rows.next().map_err(db)? {
        let version: i64 = row.get(0).map_err(db)?;
        let kind: String = row.get(1).map_err(db)?;
        let hash: String = row.get(2).map_err(db)?;
        let body: String = row.get(3).map_err(db)?;
        bytes += body.len();
        if bytes > 16 * 1024 * 1024 || all.len() >= 250 {
            break;
        }
        let Ok(data) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        if data["hidden"] == true || data["pending"] == true {
            continue;
        }
        let mut add = |id: Option<usize>,
                       pos: usize,
                       label: &str,
                       raw: &str,
                       level: &str,
                       truncated: bool| {
            if all.len() >= 250 {
                return;
            }
            let (text, clipped) = clip(raw, 600);
            if text.trim().is_empty() {
                return;
            }
            checks.push((study, version, id));
            all.push(Passage {
                key: format!("v{version}.{}.{pos}", id.unwrap_or(0)),
                version,
                digest: hash.clone(),
                kind: level.into(),
                title: clip(label, 140).0,
                text,
                clipped: clipped || truncated,
            });
        };
        match kind.as_str() {
            "literature" => {
                for (i, s) in data["evidence"]["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let Some(id) = s["id"].as_u64().filter(|n| *n > 0) else {
                        continue;
                    };
                    let Some(level @ ("abstract" | "fulltext_excerpt")) = s["level"].as_str()
                    else {
                        continue;
                    };
                    add(
                        Some(id as usize),
                        i + 1,
                        s["title"].as_str().unwrap_or(""),
                        s["text"].as_str().unwrap_or(""),
                        level,
                        s["truncated"] == true,
                    );
                }
            }
            "discovery" => {
                for (i, p) in data["papers"].as_array().into_iter().flatten().enumerate() {
                    for (j, s) in p["sources"].as_array().into_iter().flatten().enumerate() {
                        add(
                            Some(i + 1),
                            j + 1,
                            p["title"].as_str().unwrap_or(""),
                            s["abstract"]["text"].as_str().unwrap_or(""),
                            "abstract",
                            s["abstract"]["truncated"] == true,
                        );
                    }
                }
            }
            "analysis" if validation::analysis_ready(&data) => {
                let receipt = &data["receipt"];
                if let Some(metrics) = receipt["metrics"].as_object() {
                    for (i, (name, n)) in metrics.iter().enumerate() {
                        if n.is_number() && name.len() <= 160 {
                            let value = validation::metric_text(receipt, name, n);
                            add(
                                None,
                                i + 1,
                                name,
                                &format!("{name} = {value}"),
                                "metric",
                                false,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let allowed = validation::citable(c, project, &checks)?;
    let sources = all
        .into_iter()
        .zip(allowed)
        .filter_map(|(item, ok)| ok.then_some(item))
        .collect();
    Ok(Library { chapters, sources })
}
