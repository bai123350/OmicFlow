//! Import only reviewed connection metadata. Discovery and authorization stay explicit.
#[cfg(test)]
mod tests;
use super::{decode, endpoint, init, insert_profile};
use crate::{
    models::CredentialSnapshot,
    projects::{
        extensions::{packages, project_mcp_bytes},
        ProjectStore,
    },
    storage::chat::ChatStore,
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{
    de::{Error as _, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};
use tauri::State;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Declaration {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub issue: Option<String>,
}
impl Declaration {
    pub(crate) fn contains_secret(&self, keys: &CredentialSnapshot) -> bool {
        keys.contains_key(&self.name)
            || self.endpoint.as_ref().is_some_and(|s| keys.contains_key(s))
    }
}
const MAX: usize = 128;
const STALE: &str = "来源、可用条目或项目连接已变化，请重新预览。";
fn safe_id(name: &str, keys: &CredentialSnapshot) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !keys.contains_key(name)
}
fn declare(
    name: &str,
    definition: &Value,
    index: usize,
    keys: &CredentialSnapshot,
    native: bool,
) -> Declaration {
    let valid = safe_id(name, keys);
    let mut row = Declaration {
        name: if valid {
            name.to_owned()
        } else {
            format!("未显示名称的条目 {}", index + 1)
        },
        endpoint: None,
        issue: None,
    };
    let reason = if !valid {
        Some("名称无效或包含已登记凭据。")
    } else if native || definition.get("command").is_some() || definition["type"] == "stdio" {
        Some("此项使用 stdio 或本地脚本，已跳过。")
    } else if definition.get("headers").is_some() || definition.get("env").is_some() {
        Some("此项含标头或环境配置，已跳过。兼容端点的 Bearer 凭据可在连接设置中保存。")
    } else if !definition
        .as_object()
        .is_some_and(|o| o.keys().all(|k| matches!(k.as_str(), "type" | "url")))
        || definition["type"] != "http"
    {
        Some("仅支持 type 为 http 且只有端点 URL 的 Streamable HTTP 声明。")
    } else {
        row.endpoint = definition["url"].as_str().and_then(import_endpoint);
        if row.endpoint.is_none() {
            Some("请核对 HTTPS 端点。支持根路径、/mcp、/api/mcp、/v1/mcp、/mcp/v1 和 /api/v1/mcp，且需移除凭据、查询参数及占位符。")
        } else if name.eq_ignore_ascii_case("pubmed")
            || name.eq_ignore_ascii_case("wisp-study")
            || crate::research::sources::all().any(|s| s.id.eq_ignore_ascii_case(name))
            || row.endpoint.as_deref() == Some(crate::research::pubmed::ENDPOINT)
        {
            Some("已由内置科研连接管理。")
        } else {
            None
        }
    };
    row.issue = reason.map(str::to_owned);
    row
}
fn import_endpoint(input: &str) -> Option<String> {
    let rest = input.strip_prefix("https://")?;
    if input.contains(['%', '{', '}', '$', '\\', '?', '#', '@']) {
        return None;
    }
    let (_, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let route = tail.strip_suffix('/').unwrap_or(tail);
    if !matches!(
        route,
        "" | "mcp" | "api/mcp" | "v1/mcp" | "mcp/v1" | "api/v1/mcp"
    ) {
        return None;
    }
    endpoint(input).ok()
}
fn unique_servers<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, Value>, D::Error> {
    struct Servers;
    impl<'de> Visitor<'de> for Servers {
        type Value = BTreeMap<String, Value>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("mcpServers object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut servers = BTreeMap::new();
            while let Some((k, v)) = map.next_entry()? {
                if servers.len() >= MAX || servers.insert(k, v).is_some() {
                    return Err(A::Error::custom("重复名称或条目过多"));
                }
            }
            Ok(servers)
        }
    }
    input.deserialize_map(Servers)
}
pub(crate) fn sidecar(bytes: &[u8], keys: &CredentialSnapshot) -> Result<Vec<Declaration>, String> {
    #[derive(Deserialize)]
    struct File {
        #[serde(rename = "mcpServers", deserialize_with = "unique_servers")]
        servers: BTreeMap<String, Value>,
    }
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let file: File = serde_json::from_slice(json)
        .map_err(|_| "无法读取 mcpServers，请检查 JSON、重复名称及 128 项上限。")?;
    Ok(file
        .servers
        .into_iter()
        .enumerate()
        .map(|(i, (name, def))| declare(&name, &def, i, keys, false))
        .collect())
}
pub(crate) fn native(
    servers: &[Value],
    keys: &CredentialSnapshot,
) -> Result<Vec<Declaration>, String> {
    if servers.len() > MAX {
        return Err("插件 MCP 声明超过 128 项。".into());
    }
    Ok(servers
        .iter()
        .enumerate()
        .map(|(i, def)| declare(def["id"].as_str().unwrap_or(""), def, i, keys, true))
        .collect())
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Source {
    Project,
    Plugin { key: String },
}
#[derive(Serialize)]
pub(crate) struct Preview {
    revision: String,
    entries: Vec<Declaration>,
}
fn review(conn: &Connection, project: &str, source: &Source) -> Result<Preview, String> {
    init(conn)?;
    let keys = CredentialSnapshot::read();
    let (hash, mut entries) = match source {
        Source::Project => {
            let bytes = project_mcp_bytes(project)?.ok_or("此项目中没有 .mcp.json。")?;
            let h = format!("{:x}", Sha256::digest(&bytes));
            (h, sidecar(&bytes, &keys)?)
        }
        Source::Plugin { key } => packages::plugin_declarations(conn, key, &keys)?,
    };
    if entries.len() > MAX {
        return Err("MCP 声明超过 128 项。".into());
    }
    let mut known_names = BTreeSet::new();
    let mut known_urls = BTreeSet::new();
    let mut statement = conn
        .prepare("SELECT body FROM custom_research_mcp WHERE project=?1")
        .map_err(|e| e.to_string())?;
    for body in statement
        .query_map([project], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
    {
        let p = decode(&body.map_err(|e| e.to_string())?)?;
        known_names.insert(p.title.to_lowercase());
        known_urls.insert(p.endpoint);
    }
    let mut counts = BTreeMap::new();
    let mut urls = BTreeMap::new();
    for e in &entries {
        *counts.entry(e.name.to_lowercase()).or_insert(0) += 1;
        if let Some(url) = &e.endpoint {
            *urls.entry(url.clone()).or_insert(0) += 1;
        }
    }
    for e in &mut entries {
        if let Some(url) = e.endpoint.as_deref().filter(|_| e.issue.is_none()) {
            let name = e.name.to_lowercase();
            e.issue = if known_names.contains(&name) || known_urls.contains(url) {
                Some("项目已有同名或相同端点的连接。".into())
            } else if counts[&name] > 1 || urls[url] > 1 {
                Some("来源中有重复名称或端点。".into())
            } else {
                None
            };
        }
    }
    let identity =
        serde_json::to_vec(&(project, source, hash, &entries)).map_err(|_| "无法生成预览。")?;
    Ok(Preview {
        revision: format!("{:x}", Sha256::digest(identity)),
        entries,
    })
}
#[tauri::command]
pub(crate) async fn preview_mcp_import(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    project_path: String,
    source: Source,
) -> Result<Preview, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |conn| review(&conn, &project_path, &source))
        .await
}
fn apply(
    conn: &mut Connection,
    project: &str,
    source: &Source,
    revision: &str,
    selected: Vec<usize>,
) -> Result<usize, String> {
    if selected.is_empty() || selected.len() > MAX {
        return Err("请选择要导入的 HTTPS 连接。".into());
    }
    let count = selected.len();
    let selected: BTreeSet<_> = selected.into_iter().collect();
    if selected.len() != count {
        return Err("选择项有重复，请重新选择。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let preview = review(&tx, project, source)?;
    if preview.revision != revision {
        return Err(STALE.into());
    }
    for i in selected {
        let e = preview
            .entries
            .get(i)
            .filter(|e| e.issue.is_none())
            .ok_or(STALE)?;
        let url = e.endpoint.clone().ok_or(STALE)?;
        insert_profile(&tx, project, e.name.clone(), url)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(count)
}
#[tauri::command]
pub(crate) async fn apply_mcp_import(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    project_path: String,
    source: Source,
    revision: String,
    selected: Vec<usize>,
) -> Result<usize, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut conn| apply(&mut conn, &project_path, &source, &revision, selected))
        .await
}
