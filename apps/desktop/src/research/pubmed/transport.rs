//! Streamable HTTP sessions for PubMed and project-approved research indexes.
//! The caller selects the allowed operations for each session.
use reqwest::{header, Client, Response};
use serde_json::{json, Value};
use std::time::Duration;

const VERSION: &str = "2025-06-18";
const SESSION_HEADER: &str = "mcp-session-id";
const MAX_REPLY: usize = 1024 * 1024;
const BAD_REPLY: &str = "PubMed MCP 返回了无效的协议响应。";

#[derive(Debug)]
pub(crate) enum RequestError {
    Timeout,
    Http(u16),
    Tool(String),
    Other(String),
}

impl RequestError {
    pub(super) fn transient(&self) -> bool {
        matches!(self, Self::Timeout | Self::Http(502..=504))
    }
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("PubMed MCP 请求超时。"),
            Self::Http(status) => write!(f, "PubMed MCP 请求失败（HTTP {status}）。"),
            Self::Tool(name) => write!(f, "PubMed MCP 工具 {name} 无法完成本次查询。"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl From<&str> for RequestError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

impl From<RequestError> for String {
    fn from(error: RequestError) -> Self {
        error.to_string()
    }
}

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(concat!("OmicFlow/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
}

pub(crate) struct Session<'a> {
    client: Client,
    endpoint: &'a str,
    session_id: Option<header::HeaderValue>,
    peer_token: Option<String>,
    initialized: bool,
    sequence: u64,
    tools: Vec<String>,
}

impl<'a> Session<'a> {
    pub(super) async fn open(client: Client, endpoint: &'a str) -> Result<Self, RequestError> {
        let mut session = Self::new(client, endpoint);
        if let Err(error) = session.initialize().await {
            session.close().await;
            return Err(error);
        }
        Ok(session)
    }

    fn new(client: Client, endpoint: &'a str) -> Self {
        Self {
            client,
            endpoint,
            session_id: None,
            peer_token: None,
            initialized: false,
            sequence: 0,
            tools: Vec::new(),
        }
    }

    async fn negotiate(&mut self) -> Result<(), RequestError> {
        let handshake = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": VERSION, "capabilities": {},
                    "clientInfo":{"name":"OmicFlow","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        if handshake["protocolVersion"] != VERSION
            || !handshake["capabilities"]["tools"].is_object()
        {
            return Err("PubMed MCP 服务不支持当前工具协议。".into());
        }
        self.initialized = true;
        let notification = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        self.post(&notification).await?;
        Ok(())
    }

    async fn initialize(&mut self) -> Result<(), RequestError> {
        self.negotiate().await?;
        let mut args = json!({});
        for _ in 0..8 {
            let result = self.request("tools/list", args).await?;
            let tools = result["tools"].as_array().ok_or(BAD_REPLY)?;
            for definition in tools {
                if let Some(name @ ("search_articles" | "get_article_metadata")) =
                    definition["name"].as_str()
                {
                    self.tools.push(name.to_owned());
                }
            }
            if self.tools.iter().any(|s| s == "search_articles")
                && self.tools.iter().any(|s| s == "get_article_metadata")
            {
                break;
            }
            let Some(cursor) = result["nextCursor"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 2048)
            else {
                break;
            };
            args = json!({"cursor": cursor});
        }
        Ok(())
    }

    pub(crate) async fn custom_catalog(
        client: Client,
        endpoint: &'a str,
        peer_token: Option<String>,
    ) -> Result<(Self, Vec<Value>), RequestError> {
        let mut session = Self::new(client, endpoint);
        session.peer_token = peer_token;
        let result = async {
            session.negotiate().await?;
            let mut catalog = Vec::new();
            let mut args = json!({});
            for _ in 0..8 {
                let mut response = session.request("tools/list", args).await?;
                let page = response["tools"].as_array_mut().ok_or(BAD_REPLY)?;
                if catalog.len() + page.len() > 128 {
                    return Err("MCP 工具目录超过 128 项。".into());
                }
                catalog.append(page);
                match response.get("nextCursor") {
                    None | Some(Value::Null) => return Ok(catalog),
                    Some(c) => {
                        let cursor = c
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 2048)
                            .ok_or(BAD_REPLY)?;
                        args = json!({"cursor":cursor});
                    }
                }
            }
            Err("MCP 工具目录超过 8 页。".into())
        }
        .await;
        match result {
            Ok(tools) => Ok((session, tools)),
            Err(e) => {
                session.close().await;
                Err(e)
            }
        }
    }

    pub(crate) async fn search_publications(
        &mut self,
        name: &str,
        query: &str,
    ) -> Result<Value, RequestError> {
        self.request(
            "tools/call",
            json!({"name":name,"arguments":{"query":query}}),
        )
        .await
    }

    fn headers(&self) -> header::HeaderMap {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json, text/event-stream"),
        );
        if self.initialized {
            headers.insert(
                "mcp-protocol-version",
                header::HeaderValue::from_static(VERSION),
            );
        }
        if let Some(id) = &self.session_id {
            headers.insert(SESSION_HEADER, id.clone());
        }
        headers
    }

    async fn post(&self, message: &Value) -> Result<Response, RequestError> {
        let ticket =
            super::super::cooldown::Ticket::begin(self.endpoint).map_err(RequestError::Other)?;
        let response = self
            .client
            .post(self.endpoint)
            .headers(self.headers())
            .json(message)
            .send()
            .await
            .map_err(network_error)?;
        ticket.check(&response).map_err(RequestError::Other)?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(RequestError::Http(response.status().as_u16()))
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, RequestError> {
        self.sequence += 1;
        let message = json!({"jsonrpc":"2.0","method":method,"id":self.sequence,"params":params});
        let response = self.post(&message).await?;
        if method == "initialize" {
            if let Some(value) = response.headers().get(SESSION_HEADER) {
                if value.is_empty()
                    || value.len() > 512
                    || !value.as_bytes().iter().all(u8::is_ascii_graphic)
                {
                    return Err(BAD_REPLY.into());
                }
                let mut id = value.clone();
                id.set_sensitive(true);
                self.session_id = Some(id);
            }
        }
        let result = read_rpc(response, self.sequence).await?;
        if self
            .peer_token
            .as_deref()
            .is_some_and(|token| echoes_token(&result, token))
        {
            return Err("MCP 响应含本连接的 Bearer 凭据，已停止读取。".into());
        }
        Ok(result)
    }

    pub(super) async fn call(&mut self, name: &str, args: Value) -> Result<Value, RequestError> {
        if !self.tools.iter().any(|s| s == name) {
            return Err(RequestError::Other(format!(
                "PubMed MCP 未提供 {name} 工具。"
            )));
        }
        let result = self
            .request("tools/call", json!({"name":name,"arguments":args}))
            .await?;
        if result["isError"] == true {
            return Err(RequestError::Tool(name.to_owned()));
        }
        if result["structuredContent"].is_object() {
            return Ok(result["structuredContent"].clone());
        }
        result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| serde_json::from_str::<Value>(part["text"].as_str()?).ok())
            .find(Value::is_object)
            .ok_or_else(|| "PubMed MCP 未返回可核对的书目数据。".into())
    }

    fn terminate(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.session_id.as_ref()?;
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let request = self
            .client
            .delete(self.endpoint)
            .headers(self.headers())
            .timeout(Duration::from_secs(3));
        self.session_id = None;
        Some(runtime.spawn(async move {
            let _ = request.send().await;
        }))
    }

    pub(crate) async fn close(&mut self) {
        if let Some(cleanup) = self.terminate() {
            let _ = cleanup.await;
        }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // A stopped request drops its network future. Release any established
        // session even when the caller cannot reach the normal close().await.
        drop(self.terminate());
    }
}

// Inspect decoded JSON strings so quoting or escaping cannot hide an echoed token.
pub(crate) fn echoes_token(value: &Value, token: &str) -> bool {
    match value {
        Value::String(text) => text.contains(token),
        Value::Array(values) => values.iter().any(|v| echoes_token(v, token)),
        Value::Object(fields) => fields
            .iter()
            .any(|(k, v)| k.contains(token) || echoes_token(v, token)),
        _ => false,
    }
}

fn network_error(error: reqwest::Error) -> RequestError {
    if error.is_timeout() {
        RequestError::Timeout
    } else {
        "无法完成 PubMed MCP 网络请求，请检查连接。".into()
    }
}

fn rpc_result(mut value: Value, id: u64) -> Result<Value, RequestError> {
    if value["jsonrpc"] != "2.0" || value["id"].as_u64() != Some(id) {
        return Err(BAD_REPLY.into());
    }
    if let Some(code) = value["error"]["code"].as_i64() {
        return Err(RequestError::Other(format!(
            "PubMed MCP 协议错误（{code}）。"
        )));
    }
    value
        .as_object_mut()
        .and_then(|obj| obj.remove("result"))
        .filter(Value::is_object)
        .ok_or_else(|| BAD_REPLY.into())
}

async fn read_rpc(mut response: Response, id: u64) -> Result<Value, RequestError> {
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    let stream = mime.eq_ignore_ascii_case("text/event-stream");
    if !stream && !mime.eq_ignore_ascii_case("application/json") {
        return Err(BAD_REPLY.into());
    }
    let mut bytes = Vec::new();
    let mut consumed = 0;
    let mut event = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > MAX_REPLY - bytes.len() {
            return Err("PubMed MCP 响应超过 1 MiB。".into());
        }
        let start = bytes.len();
        bytes.extend_from_slice(&chunk);
        if stream {
            for (offset, _) in chunk.iter().enumerate().filter(|(_, b)| **b == b'\n') {
                let end = start + offset;
                let line = &bytes[consumed..end];
                consumed = end + 1;
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line.is_empty() && !event.is_empty() {
                    let value: Value = serde_json::from_slice(&event).map_err(|_| BAD_REPLY)?;
                    event.clear();
                    // Server notifications can precede the response on the same stream.
                    if value.get("id").is_some() {
                        return rpc_result(value, id);
                    }
                } else if let Some(data) = line.strip_prefix(b"data:") {
                    event.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                    event.push(b'\n');
                }
            }
        }
    }
    if stream {
        return Err("PubMed MCP 事件流在收到工具回执前结束。".into());
    }
    rpc_result(serde_json::from_slice(&bytes).map_err(|_| BAD_REPLY)?, id)
}
