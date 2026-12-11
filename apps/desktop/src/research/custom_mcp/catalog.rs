use crate::models::CredentialSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Tool {
    pub name: String,
    pub description: String,
    pub fingerprint: String,
    pub eligible: bool,
}

// Only the public keyword search grammar is supported. Tools which accept
// identifiers, URLs, commands or further required fields have no runtime binding.
fn eligible(item: &Value, name: &str) -> bool {
    if !matches!(
        name,
        "search_articles"
            | "search_papers"
            | "search_literature"
            | "search_publications"
            | "search_datasets"
            | "search_books"
            | "search_works"
    ) || item["annotations"]["readOnlyHint"] != true
        || item["annotations"]
            .get("destructiveHint")
            .is_some_and(|v| v.as_bool() != Some(false))
    {
        return false;
    }
    let s = &item["inputSchema"];
    s["type"] == "object"
        && s["properties"]["query"]["type"] == "string"
        && ![
            "$ref",
            "oneOf",
            "allOf",
            "anyOf",
            "if",
            "not",
            "dependencies",
            "dependentRequired",
        ]
        .iter()
        .any(|key| s.get(key).is_some())
        && s.get("required")
            .is_none_or(|r| r.as_array().is_some_and(|l| l.iter().all(|n| n == "query")))
}

pub(super) fn tools(values: Vec<Value>) -> Result<Vec<Tool>, String> {
    let creds = CredentialSnapshot::read();
    let mut names = BTreeSet::new();
    let mut tools = Vec::new();
    for value in values {
        let name = value["name"]
            .as_str()
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 96
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
            })
            .ok_or("MCP 工具名无效。")?;
        if !names.insert(name.to_owned()) || creds.contains_key(name) {
            return Err("MCP 目录含重复工具或凭据。".into());
        }
        let description = value["description"].as_str().unwrap_or("");
        let description = if creds.contains_key(description) {
            String::new()
        } else {
            crate::research::byte_prefix(
                &description.split_whitespace().collect::<Vec<_>>().join(" "),
                384,
            )
            .to_owned()
        };
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&value).map_err(|_| "工具目录无效。")?)
        );
        tools.push(Tool {
            name: name.into(),
            description,
            fingerprint,
            eligible: eligible(&value, name),
        });
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}

pub(crate) struct Hit {
    pub title: String,
    pub is_abstract: bool,
    pub excerpt: Option<String>,
    pub url: Option<String>,
}

fn plain_text(value: &Value, creds: &CredentialSnapshot) -> Option<String> {
    let value = value.as_str()?;
    if value.is_empty() || creds.contains_key(value) {
        return None;
    }
    let plain = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() || creds.contains_key(&plain) {
        return None;
    }
    Some(plain)
}

fn text(value: &Value, max: usize, creds: &CredentialSnapshot) -> Option<String> {
    plain_text(value, creds).map(|plain| crate::research::byte_prefix(&plain, max).into())
}

pub(super) fn hits(value: Value) -> Result<Vec<Hit>, String> {
    if value["isError"] == true {
        return Err("自定义 MCP 报告科研检索失败。".into());
    }
    let creds = CredentialSnapshot::read();
    let body = &value["structuredContent"];
    let records = ["records", "results", "items"]
        .into_iter()
        .find_map(|key| body[key].as_array());
    if let Some(records) = records {
        let mut hits = Vec::new();
        for item in records.iter().take(5) {
            let title =
                text(&item["title"], 512, &creds).ok_or("MCP 检索记录缺少可显示的题名。")?;
            let abstract_text = plain_text(&item["abstract"], &creds).filter(|value| {
                let marker = value.trim_matches(['[', ']', '.']);
                !["abstract not available", "no abstract available"]
                    .iter()
                    .any(|missing| marker.eq_ignore_ascii_case(missing))
            });
            let is_abstract = abstract_text.is_some();
            let excerpt = abstract_text
                .map(|value| {
                    crate::research::pubmed::abstract_within_bytes(&value, 1400).into_owned()
                })
                .or_else(|| {
                    ["summary", "description"]
                        .into_iter()
                        .find_map(|key| text(&item[key], 1400, &creds))
                });
            let url = item["url"]
                .as_str()
                .filter(|s| !creds.contains_key(s))
                .and_then(crate::research::sources::citation_url)
                .filter(|u| u.query().is_none() && u.fragment().is_none())
                .map(|u| u.to_string())
                .or_else(|| {
                    item["doi"]
                        .as_str()
                        .filter(|s| !creds.contains_key(s))
                        .and_then(crate::research::doi::resolver_url)
                        .map(|u| u.to_string())
                });
            hits.push(Hit {
                title,
                is_abstract,
                excerpt,
                url,
            });
        }
        return Ok(hits);
    }
    let content = value["content"]
        .as_array()
        .ok_or("MCP 需要返回文本或含 records、results、items 的结构化结果。")?;
    let mut hits = Vec::new();
    for block in content.iter().filter(|b| b["type"] == "text").take(5) {
        if let Some(excerpt) = text(&block["text"], 1400, &creds) {
            hits.push(Hit {
                title: format!("连接器检索结果 {}", hits.len() + 1),
                is_abstract: false,
                excerpt: Some(excerpt),
                url: None,
            });
        }
    }
    if !content.is_empty() && hits.is_empty() {
        return Err("MCP 返回的内容未包含可用的科研文本。".into());
    }
    Ok(hits)
}
