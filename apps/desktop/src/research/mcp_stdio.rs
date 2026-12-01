use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(super) const VERSION: &str = "2025-06-18";
pub(super) const MAX_FRAME: u64 = 1024 * 1024;

pub(super) struct Session<R, W> {
    reader: R,
    writer: W,
    label: &'static str,
    sequence: u64,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Session<R, W> {
    pub(super) fn new(reader: R, writer: W, label: &'static str) -> Self {
        Self {
            reader,
            writer,
            label,
            sequence: 0,
        }
    }

    fn invalid(&self) -> String {
        format!("{} 返回了无效响应。", self.label)
    }

    async fn send(&mut self, message: Value) -> Result<(), String> {
        let error = || format!("无法向 {} 发送请求。", self.label);
        let mut frame = serde_json::to_vec(&message).map_err(|_| error())?;
        frame.push(b'\n');
        self.writer.write_all(&frame).await.map_err(|_| error())?;
        self.writer.flush().await.map_err(|_| error())
    }

    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        for _ in 0..8 {
            let mut frame = Vec::new();
            (&mut self.reader)
                .take(MAX_FRAME + 1)
                .read_until(b'\n', &mut frame)
                .await
                .map_err(|_| format!("无法读取 {} 回执。", self.label))?;
            if frame.len() as u64 > MAX_FRAME {
                return Err(format!("{} 单条响应超过 1 MiB。", self.label));
            }
            if frame.last() != Some(&b'\n') {
                return Err(self.invalid());
            }
            let mut message: Value = serde_json::from_slice(&frame).map_err(|_| self.invalid())?;
            if message["jsonrpc"] != "2.0" {
                return Err(self.invalid());
            }
            if message.get("id").is_none() && message["method"].is_string() {
                continue;
            }
            if message["id"].as_u64() != Some(id) {
                return Err(self.invalid());
            }
            if let Some(code) = message["error"]["code"].as_i64() {
                return Err(format!("{} 协议错误（{code}）。", self.label));
            }
            return message
                .as_object_mut()
                .and_then(|object| object.remove("result"))
                .filter(Value::is_object)
                .ok_or_else(|| self.invalid());
        }
        Err(self.invalid())
    }

    pub(super) async fn initialize(&mut self, server: &str) -> Result<(), String> {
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
            || handshake["serverInfo"]["name"] != server
            || !handshake["capabilities"]["tools"].is_object()
        {
            return Err(format!("{} 不支持当前连接协议。", self.label));
        }
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await
    }

    pub(super) async fn call(
        &mut self,
        name: &str,
        args: Value,
        trusted_error: bool,
    ) -> Result<Value, String> {
        let mut result = self
            .request("tools/call", json!({"name":name,"arguments":args}))
            .await?;
        if !matches!(result["isError"], Value::Null | Value::Bool(false)) {
            // A mounted connector owns the message only when it is one we ship.
            if trusted_error {
                if let Some(message) = result["content"][0]["text"]
                    .as_str()
                    .filter(|s| s.len() <= 512)
                {
                    return Err(message.into());
                }
            }
            return Err(format!("{} 无法完成本次文献查询。", self.label));
        }
        if let Some(content) = result
            .as_object_mut()
            .and_then(|r| r.remove("structuredContent"))
        {
            return content
                .is_object()
                .then_some(content)
                .ok_or_else(|| self.invalid());
        }
        result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| serde_json::from_str::<Value>(part["text"].as_str()?).ok())
            .find(Value::is_object)
            .ok_or_else(|| self.invalid())
    }
}
