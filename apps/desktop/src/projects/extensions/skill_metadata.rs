use crate::{models::CredentialSnapshot, research::paper_skills::PAPER_SKILLS};
use serde::{de, Deserialize, Deserializer, Serialize};
use serde_saphyr::{Budget, Options};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const INVALID_YAML: &str = "SKILL.md 头部需要有效的 YAML，并提供 name 和 description。";

#[derive(Serialize)]
pub(super) struct SkillDetails {
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) issue: Option<&'static str>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    description: String,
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

fn frontmatter(file: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut reader = BufReader::new(file.take(MAX_HEADER_BYTES as u64 + 1));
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

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn parse(
    file: impl Read,
    name: &str,
    credentials: &CredentialSnapshot,
) -> Result<String, &'static str> {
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
    if header.name != name {
        return Err("SKILL.md 中的 name 与技能目录名不一致。");
    }
    let description = header.description.trim();
    if !(1..=1024).contains(&description.chars().count()) {
        return Err("技能 description 须为 1–1024 个字符。");
    }
    if description.chars().any(|c| {
        (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err("技能说明包含不适合显示的字符。");
    }
    let normalized = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if credentials.contains_key(description) || credentials.contains_key(&normalized) {
        return Err("技能说明包含模型凭据。");
    }
    Ok(normalized)
}

pub(super) fn describe(
    path: &Path,
    initial: &fs::Metadata,
    name: &str,
    credentials: &CredentialSnapshot,
) -> Result<String, &'static str> {
    if PAPER_SKILLS
        .iter()
        .any(|skill| skill.name.eq_ignore_ascii_case(name))
    {
        return Err("项目技能与同名内置技能冲突。");
    }
    let file = super::open_regular(path, initial, "SKILL.md")
        .map_err(|_| "无法打开项目内的 SKILL.md。")?;
    parse(file, name, credentials)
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
        assert!(parse(oversized.as_bytes(), "analysis", &creds)
            .unwrap_err()
            .contains("16 KiB"));
        for malformed in [
            "---\n[analysis, summary]\n---",
            "---\nname: analysis\nname: other\ndescription: summary\n---",
            "---\nname: analysis\ndescription: [summary]\n---",
            "---\nname: analysis\n---",
        ] {
            assert_eq!(
                parse(malformed.as_bytes(), "analysis", &creds),
                Err(INVALID_YAML)
            );
        }
        assert_eq!(
            parse(
                b"---\nname: analysis\ndescription: 'summary: with punctuation'\n---".as_slice(),
                "analysis",
                &creds
            )
            .unwrap(),
            "summary: with punctuation"
        );
        let controls = "---\nname: analysis\ndescription: \"trusted \\u202ename\"\n---";
        assert!(parse(controls.as_bytes(), "analysis", &creds)
            .unwrap_err()
            .contains("字符"));
        for invalid in ["Upper", "-lead", "repeat--dash", "tail-", "中文"] {
            assert!(!valid_name(invalid));
        }
    }
}
