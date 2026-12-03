use crate::{models::CredentialSnapshot, research::paper_skills};
use serde::{de, Deserialize, Deserializer, Serialize};
use serde_saphyr::{Budget, Options};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024;
const MAX_RESEARCH_DESCRIPTION_BYTES: usize = 768;
const INVALID_YAML: &str = "SKILL.md 头部需要有效的 YAML，并提供 name 和 description。";

#[derive(Serialize)]
pub(super) struct SkillDetails {
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) issue: Option<&'static str>,
    pub(super) research: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Description {
    pub(super) name: String,
    pub(super) text: String,
    pub(super) research: bool,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    description: String,
    #[serde(default)]
    metadata: serde_json::Value,
}

// Agent Skills frontmatter is a mapping. Serde structs also accept sequences by default.
fn mapping<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Header, D::Error> {
    struct HeaderMap;
    impl<'de> de::Visitor<'de> for HeaderMap {
        type Value = Header;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a skill metadata mapping")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, access: A) -> Result<Header, A::Error> {
            Header::deserialize(de::value::MapAccessDeserializer::new(access))
        }
    }
    deserializer.deserialize_map(HeaderMap)
}

#[derive(Deserialize)]
struct Frontmatter(#[serde(deserialize_with = "mapping")] Header);

fn frontmatter(file: &mut impl BufRead) -> Result<Vec<u8>, &'static str> {
    let mut reader = file.take(MAX_HEADER_BYTES as u64 + 1);
    let mut line = Vec::new();
    let mut header = Vec::new();
    let mut used = 0;
    loop {
        line.clear();
        let length = reader
            .read_until(b'\n', &mut line)
            .map_err(|_| "无法读取 SKILL.md 的元数据。")?;
        if length == 0 {
            return Err("SKILL.md 缺少由 --- 分隔的 YAML 头部。");
        }
        let first = used == 0;
        used += length;
        if used > MAX_HEADER_BYTES {
            return Err("SKILL.md 的 YAML 头部超过 16 KiB。");
        }
        let content = line.trim_ascii_end();
        if first {
            if content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content) != b"---" {
                return Err("SKILL.md 缺少由 --- 分隔的 YAML 头部。");
            }
        } else if content == b"---" {
            return Ok(header);
        } else {
            header.extend(&line);
        }
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn unsupported_text_char(c: char) -> bool {
    (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn parse(
    file: &mut impl BufRead,
    name: &str,
    credentials: &CredentialSnapshot,
) -> Result<Description, &'static str> {
    let header = read_header(file, credentials)?;
    if header.name != name {
        return Err("SKILL.md 中的 name 与技能目录名不一致。");
    }
    Ok(header)
}

fn read_header(
    file: &mut impl BufRead,
    credentials: &CredentialSnapshot,
) -> Result<Description, &'static str> {
    let header = frontmatter(file)?;
    let yaml =
        std::str::from_utf8(&header).map_err(|_| "SKILL.md 的 YAML 头部需要 UTF-8 编码。")?;
    let mut budget = Budget::default();
    budget.max_events = 2048;
    budget.max_aliases = 16;
    budget.max_depth = 32;
    let mut options = Options::default();
    options.budget = Some(budget);
    let Frontmatter(header) =
        serde_saphyr::from_str_with_options(yaml, options).map_err(|_| INVALID_YAML)?;
    if !valid_name(&header.name) {
        return Err("技能 name 须为 1–64 个小写英文字母、数字或连字符，连字符不可连续或位于首尾。");
    }
    let description = header.description.trim();
    if !(1..=1024).contains(&description.chars().count()) {
        return Err("技能 description 须为 1–1024 个字符。");
    }
    if description.chars().any(unsupported_text_char) {
        return Err("技能说明包含不适合显示的字符。");
    }
    let normalized = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if credentials.contains_key(description) || credentials.contains_key(&normalized) {
        return Err("技能说明包含模型凭据。");
    }
    let research = header.metadata["omicflow-research"].as_str() == Some("true")
        && normalized.len() <= MAX_RESEARCH_DESCRIPTION_BYTES;
    Ok(Description {
        name: header.name,
        text: normalized,
        research,
    })
}

fn open(
    path: &Path,
    initial: &fs::Metadata,
    name: &str,
) -> Result<BufReader<fs::File>, &'static str> {
    if paper_skills::all().any(|skill| skill.name.eq_ignore_ascii_case(name)) {
        return Err("项目技能与同名内置技能冲突。");
    }
    super::open_regular(path, initial, "SKILL.md")
        .map(BufReader::new)
        .map_err(|_| "无法打开项目内的 SKILL.md。")
}

pub(super) fn describe(
    path: &Path,
    initial: &fs::Metadata,
    name: &str,
    credentials: &CredentialSnapshot,
) -> Result<Description, &'static str> {
    parse(&mut open(path, initial, name)?, name, credentials)
}

pub(super) fn load_research(
    path: &Path,
    initial: &fs::Metadata,
    chosen: &super::ResearchSkill,
    credentials: &CredentialSnapshot,
) -> Result<String, &'static str> {
    let mut file = open(path, initial, &chosen.name)?;
    let metadata = parse(&mut file, &chosen.name, credentials)?;
    if !metadata.research || metadata.text != chosen.description {
        return Err("项目科研技能的元数据已变化，请重新选择。");
    }
    read_body(file, credentials)
}

pub(super) fn imported(
    input: &[u8],
    credentials: &CredentialSnapshot,
) -> Result<(Description, String), &'static str> {
    let mut file = input;
    let header = read_header(&mut file, credentials)?;
    if paper_skills::all().any(|item| item.name == header.name) {
        return Err("导入的技能与同名内置技能冲突。");
    }
    if credentials.contains_key(&header.name) || header.text.len() > MAX_RESEARCH_DESCRIPTION_BYTES
    {
        return Err("科研技能名称含凭据或描述超过 768 字节。");
    }
    Ok((header, read_body(file, credentials)?))
}

fn read_body(file: impl Read, credentials: &CredentialSnapshot) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    file.take(MAX_BODY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取项目科研技能正文。")?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err("项目科研技能正文超过 8 KiB。");
    }
    let body = std::str::from_utf8(&bytes)
        .map_err(|_| "项目科研技能正文须为 UTF-8。")?
        .trim();
    if body.is_empty() || body.chars().any(unsupported_text_char) {
        return Err("项目科研技能正文为空或含有不适合使用的字符。");
    }
    if credentials.contains_key(body) {
        return Err("项目科研技能正文包含模型凭据。");
    }
    Ok(body.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_oversized_headers_and_invalid_yaml_metadata() {
        let creds = CredentialSnapshot::read();
        let oversized = format!(
            "---\nname: analysis\ndescription: {}\n---\n",
            "x".repeat(MAX_HEADER_BYTES)
        );
        assert!(parse(&mut oversized.as_bytes(), "analysis", &creds)
            .unwrap_err()
            .contains("16 KiB"));
        for malformed in [
            "---\n[analysis, summary]\n---",
            "---\nname: analysis\nname: other\ndescription: summary\n---",
            "---\nname: analysis\ndescription: [summary]\n---",
            "---\nname: analysis\n---",
        ] {
            assert_eq!(
                parse(&mut malformed.as_bytes(), "analysis", &creds),
                Err(INVALID_YAML)
            );
        }
        assert_eq!(
            parse(
                &mut b"---\nname: analysis\ndescription: 'summary: with punctuation'\n---"
                    .as_slice(),
                "analysis",
                &creds
            )
            .unwrap()
            .text,
            "summary: with punctuation"
        );
        let controls = "---\nname: analysis\ndescription: \"trusted \\u202ename\"\n---";
        assert!(parse(&mut controls.as_bytes(), "analysis", &creds)
            .unwrap_err()
            .contains("字符"));
        for invalid in ["Upper", "-lead", "repeat--dash", "tail-", "中文"] {
            assert!(!valid_name(invalid));
        }
    }
}
