//! Per-project, opt-in connections for public bibliographic keyword searches.
mod catalog;
pub(crate) mod imports;
#[cfg(test)]
mod tests;
use super::pubmed::transport::{self, RequestError, Session};
use crate::{
    model_credentials::custom_mcp as vault, models, projects::ProjectStore,
    storage::chat::ChatStore,
};
pub(crate) use catalog::Hit;
use catalog::Tool;
use reqwest::{header, Url};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use tauri::State;
#[cfg(test)]
pub(crate) use tests::approved_search_fixture;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS custom_research_mcp(
    project TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY(project,id))";
const STALE: &str = "连接已更改或移除，请刷新后重试。";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Profile {
    id: String,
    title: String,
    endpoint: String,
    revision: i64,
    enabled: bool,
    tools: Vec<Tool>,
    approved: BTreeSet<String>,
    #[serde(default)]
    has_token: bool,
}

fn endpoint(input: &str) -> Result<String, String> {
    let err = "请填写 HTTPS MCP 端点；本机测试可用数值回环地址。地址不能含账号、查询参数或片段。";
    if input.trim() != input
        || input.len() > 2048
        || input.chars().any(|c| c.is_control() || c.is_whitespace())
        || models::contains_provider_key(input)
    {
        return Err(err.into());
    }
    let (_, rest) = input.split_once("://").ok_or(err)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let literal_loopback = ["127.0.0.1", "[::1]"].iter().any(|host| {
        authority == *host
            || authority.strip_prefix(host).is_some_and(|tail| {
                tail.starts_with(':') && tail[1..].bytes().all(|b| b.is_ascii_digit())
            })
    });
    let url = Url::parse(input).map_err(|_| err)?;
    if url.host_str().is_none()
        || authority.contains('@')
        || input.contains('\\')
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || url.scheme() == "http" && literal_loopback)
    {
        return Err(err.into());
    }
    Ok(url.to_string())
}
fn decode(raw: &str) -> Result<Profile, String> {
    serde_json::from_str(raw).map_err(|_| "保存的 MCP 档案格式无效。".into())
}
fn display(mut p: Profile, creds: &models::CredentialSnapshot) -> Profile {
    if [&p.title, &p.endpoint]
        .into_iter()
        .any(|v| creds.contains_key(v))
    {
        p.title = "连接信息含已登记凭据，请重新编辑".into();
        p.endpoint.clear();
        p.enabled = false;
        p.approved.clear();
        p.tools.clear();
    }
    p.tools
        .retain(|t| !creds.contains_key(&t.name) && !creds.contains_key(&t.description));
    p.approved.retain(|n| p.tools.iter().any(|t| t.name == *n));
    p
}
fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(SCHEMA).map_err(|e| e.to_string())
}
fn one(conn: &Connection, project: &str, id: &str) -> Result<Profile, String> {
    init(conn)?;
    let raw: String = conn
        .query_row(
            "SELECT body FROM custom_research_mcp WHERE project=?1 AND id=?2",
            params![project, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or(STALE)?;
    decode(&raw)
}
fn rows(conn: &Connection, project: &str) -> Result<Vec<Profile>, String> {
    init(conn)?;
    let mut query = conn
        .prepare("SELECT body FROM custom_research_mcp WHERE project=?1 ORDER BY rowid")
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    let mut credentials = None;
    for raw in query
        .query_map([project], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
    {
        items.push(display(
            decode(&raw.map_err(|e| e.to_string())?)?,
            credentials.get_or_insert_with(models::CredentialSnapshot::read),
        ));
    }
    Ok(items)
}
fn update(
    conn: &mut Connection,
    project: &str,
    id: &str,
    revision: i64,
    edit: impl FnOnce(&mut Profile) -> Result<(), String>,
) -> Result<Profile, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut profile = one(&tx, project, id)?;
    if profile.revision != revision {
        return Err(STALE.into());
    }
    edit(&mut profile)?;
    profile.revision += 1;
    let raw = serde_json::to_string(&profile).map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE custom_research_mcp SET revision=?3,body=?4 WHERE project=?1 AND id=?2",
        params![project, id, profile.revision, raw],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(display(profile, &models::CredentialSnapshot::read()))
}
async fn load(store: &ChatStore, project: &str, id: &str) -> Result<Profile, String> {
    let (project, id) = (project.to_owned(), id.to_owned());
    store
        .run(move |conn| {
            Ok(display(
                one(&conn, &project, &id)?,
                &models::CredentialSnapshot::read(),
            ))
        })
        .await
}
fn source_error(e: RequestError) -> String {
    match e {
        RequestError::Timeout => "自定义 MCP 请求超时。".into(),
        RequestError::Http(401 | 403) => "自定义 MCP 拒绝访问，请核对授权和 Bearer 凭据。".into(),
        RequestError::Http(code) => format!("自定义 MCP 返回 HTTP {code}。"),
        other => other.to_string().replace("PubMed MCP", "自定义 MCP"),
    }
}
async fn connect(p: &Profile) -> Result<(Session<'_>, Vec<Tool>), String> {
    let url = endpoint(&p.endpoint)?;
    let mut builder = transport::client_builder();
    let token = if p.has_token {
        Some(vault::load(&p.id, &url)?.ok_or("找不到已配置的 MCP 凭据，请重新保存。")?)
    } else {
        None
    };
    if let Some(token) = token.as_deref() {
        let mut key = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| "MCP 凭据格式无效。")?;
        key.set_sensitive(true);
        let mut headers = header::HeaderMap::new();
        headers.insert(header::AUTHORIZATION, key);
        builder = builder.default_headers(headers);
    }
    let builder = if matches!(
        Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .as_deref(),
        Some("127.0.0.1" | "[::1]")
    ) {
        builder.no_proxy()
    } else {
        crate::network::mcp_client(builder)?
    };
    let client = builder
        .build()
        .map_err(|_| "无法初始化自定义 MCP 的网络连接。")?;
    let (session, definitions) = Session::custom_catalog(client, &p.endpoint, token)
        .await
        .map_err(source_error)?;
    Ok((session, catalog::tools(definitions)?))
}

#[tauri::command]
pub(crate) async fn list_custom_mcp(
    store: State<'_, ChatStore>,
    project_path: String,
) -> Result<Vec<Profile>, String> {
    store.run(move |conn| rows(&conn, &project_path)).await
}
fn insert_profile(
    conn: &Connection,
    project: &str,
    title: String,
    endpoint: String,
) -> Result<Profile, String> {
    init(conn)?;
    let p = Profile {
        id: uuid::Uuid::new_v4().to_string(),
        title,
        endpoint,
        revision: 1,
        enabled: false,
        tools: vec![],
        approved: BTreeSet::new(),
        has_token: false,
    };
    let raw = serde_json::to_string(&p).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO custom_research_mcp(project,id,revision,body) VALUES(?1,?2,1,?3)",
        params![project, p.id, raw],
    )
    .map_err(|e| e.to_string())?;
    Ok(p)
}
#[tauri::command]
pub(crate) async fn save_custom_mcp(
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
    project_path: String,
    id: Option<String>,
    revision: Option<i64>,
    title: String,
    url: String,
) -> Result<Profile, String> {
    projects.registered_name(project_path.clone()).await?;
    let title = title.trim().to_owned();
    if title.is_empty()
        || title.chars().count() > 80
        || title.chars().any(char::is_control)
        || models::contains_provider_key(&title)
    {
        return Err("连接名称须为不含凭据的单行文本，最多 80 个字符。".into());
    }
    let url = endpoint(url.trim())?;
    store
        .run(move |mut conn| match (id, revision) {
            (None, None) => insert_profile(&conn, &project_path, title, url),
            (Some(id), Some(rev)) => update(&mut conn, &project_path, &id, rev, |p| {
                if p.endpoint != url {
                    if p.has_token {
                        vault::set(&p.id, &p.endpoint, None)?;
                    }
                    p.has_token = false;
                    p.endpoint = url;
                    p.approved.clear();
                    p.tools.clear();
                    p.enabled = false;
                }
                p.title = title;
                Ok(())
            }),
            _ => Err(STALE.into()),
        })
        .await
}
#[tauri::command]
pub(crate) async fn test_custom_mcp(
    store: State<'_, ChatStore>,
    project_path: String,
    id: String,
    revision: i64,
) -> Result<Profile, String> {
    let p = load(&store, &project_path, &id).await?;
    if p.revision != revision {
        return Err(STALE.into());
    }
    let route = crate::network::load(&store).await?;
    let tools = crate::network::scoped(route, async {
        let (mut session, tools) = connect(&p).await?;
        session.close().await;
        Ok::<_, String>(tools)
    })
    .await?;
    store
        .run(move |mut conn| {
            update(&mut conn, &project_path, &id, revision, |p| {
                p.approved.retain(|name| {
                    p.tools
                        .iter()
                        .any(|old| &old.name == name && tools.contains(old))
                });
                if p.approved.is_empty() {
                    p.enabled = false;
                }
                p.tools = tools;
                Ok(())
            })
        })
        .await
}
#[tauri::command]
pub(crate) async fn set_custom_mcp_tools(
    store: State<'_, ChatStore>,
    project_path: String,
    id: String,
    revision: i64,
    approved: BTreeSet<String>,
    enabled: bool,
) -> Result<Profile, String> {
    store
        .run(move |mut conn| {
            update(&mut conn, &project_path, &id, revision, |p| {
                if (enabled && approved.is_empty())
                    || approved
                        .iter()
                        .any(|name| !p.tools.iter().any(|t| t.eligible && &t.name == name))
                {
                    return Err("请先测试连接并选择目录中允许的只读科研检索工具。".into());
                }
                p.approved = approved;
                p.enabled = enabled;
                Ok(())
            })
        })
        .await
}
#[tauri::command]
pub(crate) async fn set_custom_mcp_token(
    store: State<'_, ChatStore>,
    project_path: String,
    id: String,
    revision: i64,
    token: Option<String>,
) -> Result<Profile, String> {
    store
        .run(move |mut conn| {
            update(&mut conn, &project_path, &id, revision, |p| {
                if let Some(value) = token.as_deref() {
                    if !value.is_empty() && (p.title.contains(value) || p.endpoint.contains(value))
                    {
                        return Err("连接名称和端点不能包含凭据。".into());
                    }
                    if models::contains_provider_key(value)
                        && vault::load(&p.id, &p.endpoint)?.as_deref() != Some(value)
                    {
                        return Err("请使用仅为此 MCP 端点配置的凭据。".into());
                    }
                }
                vault::set(&p.id, &p.endpoint, token.as_deref())?;
                p.has_token = token.is_some();
                p.enabled = false;
                p.tools.clear();
                p.approved.clear();
                Ok(())
            })
        })
        .await
}
#[tauri::command]
pub(crate) async fn remove_custom_mcp(
    store: State<'_, ChatStore>,
    project_path: String,
    id: String,
    revision: i64,
) -> Result<(), String> {
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let p = one(&tx, &project_path, &id)?;
            if p.revision != revision {
                return Err(STALE.into());
            }
            if p.has_token {
                vault::set(&id, &p.endpoint, None)?;
            }
            tx.execute(
                "DELETE FROM custom_research_mcp WHERE project=?1 AND id=?2",
                params![project_path, id],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        })
        .await
}

pub(crate) struct Approved {
    pub id: String,
    pub name: String,
    pub title: String,
    pub source: String,
    store: ChatStore,
    project: String,
    revision: i64,
    fingerprint: String,
}
pub(crate) async fn active(
    store: &ChatStore,
    project: Option<&str>,
) -> Result<Vec<Approved>, String> {
    let Some(project) = project.map(str::to_owned) else {
        return Ok(Vec::new());
    };
    let shared = store.clone();
    store
        .run(move |conn| {
            let mut active = Vec::new();
            for p in rows(&conn, &project)?.into_iter().filter(|p| p.enabled) {
                for t in p
                    .tools
                    .iter()
                    .filter(|t| t.eligible && p.approved.contains(&t.name))
                {
                    active.push(Approved {
                        id: p.id.clone(),
                        name: t.name.clone(),
                        title: format!("{} · {}", p.title, t.name),
                        source: format!("mcp:{}:{}", p.id, t.name),
                        project: project.clone(),
                        store: shared.clone(),
                        revision: p.revision,
                        fingerprint: t.fingerprint.clone(),
                    });
                }
            }
            Ok(active)
        })
        .await
}
impl Approved {
    async fn current(&self) -> Result<Profile, String> {
        let p = load(&self.store, &self.project, &self.id).await?;
        if p.revision != self.revision || !p.enabled || !p.approved.contains(&self.name) {
            return Err("MCP 授权已变化，请重新发起检索。".into());
        }
        Ok(p)
    }
    pub(crate) async fn search(&self, query: &str) -> Result<Vec<Hit>, String> {
        if !super::sources::public_query(query) {
            return Err("自定义 MCP 仅接受公开检索关键词。".into());
        }
        let p = self.current().await?;
        let (mut session, tools) = connect(&p).await?;
        let result = async {
            if !tools
                .iter()
                .any(|t| t.eligible && t.name == self.name && t.fingerprint == self.fingerprint)
            {
                return Err("远端工具声明已变化。请在设置中重新测试并授权。".into());
            }
            self.current().await?;
            catalog::hits(
                session
                    .search_publications(&self.name, query)
                    .await
                    .map_err(source_error)?,
            )
        }
        .await;
        session.close().await;
        result
    }
}
