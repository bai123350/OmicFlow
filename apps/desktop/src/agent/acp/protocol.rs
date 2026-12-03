use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::sync::watch;
use tokio::time::timeout;

const FRAME_LIMIT: u64 = 256 * 1024;
const ANSWER_LIMIT: usize = 64 * 1024;
const START_TIMEOUT: Duration = Duration::from_secs(15);
const TURN_TIMEOUT: Duration = Duration::from_secs(120);
const INVALID: &str = "外部 Agent 返回了无效的 ACP v1 消息。";

#[derive(Debug, Serialize)]
pub(crate) struct PeerInfo {
    name: Option<String>,
    pub(crate) auth_methods: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Reply {
    pub text: String,
    pub reason: String,
}

struct Wire<R, W> {
    input: R,
    output: W,
    sequence: u64,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    async fn send(&mut self, message: Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&message).map_err(|_| INVALID)?;
        bytes.push(b'\n');
        self.output
            .write_all(&bytes)
            .await
            .map_err(|_| "外部 Agent 已关闭输入。")?;
        self.output
            .flush()
            .await
            .map_err(|_| "外部 Agent 已关闭输入。".into())
    }

    async fn read(&mut self) -> Result<Value, String> {
        let mut bytes = Vec::new();
        (&mut self.input)
            .take(FRAME_LIMIT + 1)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(|_| "无法读取外部 Agent 输出。")?;
        if bytes.is_empty() {
            return Err("外部 Agent 提前退出，请确认其支持 ACP stdio。".into());
        }
        if bytes.len() as u64 > FRAME_LIMIT || bytes.last() != Some(&b'\n') {
            return Err("外部 Agent 消息超过 256 KiB 或缺少换行。".into());
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if value["jsonrpc"] != "2.0" {
            return Err(INVALID.into());
        }
        Ok(value)
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        text: &mut String,
    ) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence;
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await?;
        for _ in 0..8192 {
            let mut message = self.read().await?;
            if let Some(method) = message["method"].as_str() {
                let peer_id = message.get("id");
                if let Some(peer_id) = peer_id {
                    if !peer_id.is_string() && !peer_id.is_i64() && !peer_id.is_u64() {
                        return Err(INVALID.into());
                    }
                    let reply = if method == "session/request_permission" {
                        json!({"jsonrpc":"2.0","id":peer_id,"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":peer_id,"error":{"code":-32601,"message":"Client method unavailable"}})
                    };
                    self.send(reply).await?;
                } else if method == "session/update" && session.is_some() {
                    let params = &message["params"];
                    if params["sessionId"].as_str() != session {
                        return Err("外部 Agent 回传了其他会话的内容。".into());
                    }
                    let update = &params["update"];
                    if matches!(
                        update["sessionUpdate"].as_str(),
                        Some("tool_call" | "tool_call_update")
                    ) {
                        let _ = timeout(Duration::from_millis(500), self.send(json!({
                            "jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}
                        }))).await;
                        return Err("外部 Agent 请求使用工具，本次文本对话已中止。".into());
                    }
                    if update["sessionUpdate"] == "agent_message_chunk"
                        && update["content"]["type"] == "text"
                    {
                        let chunk = update["content"]["text"].as_str().ok_or(INVALID)?;
                        if text.len() + chunk.len() > ANSWER_LIMIT {
                            return Err("外部 Agent 的文本回复超过 64 KiB。".into());
                        }
                        text.push_str(chunk);
                    }
                }
                continue;
            }
            if message["id"].as_u64() != Some(id) {
                return Err(INVALID.into());
            }
            if let Some(code) = message["error"]["code"].as_i64() {
                return Err(if code == -32000 {
                    "外部 Agent 要求身份认证，请先在该 Agent 中登录。".into()
                } else {
                    format!("外部 Agent 的 {method} 请求失败（{code}）。")
                });
            }
            return message
                .as_object_mut()
                .and_then(|m| m.remove("result"))
                .filter(Value::is_object)
                .ok_or_else(|| INVALID.into());
        }
        Err("外部 Agent 的消息数量超过单轮上限。".into())
    }

    async fn initialize(&mut self) -> Result<PeerInfo, String> {
        let result = self
            .request(
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{},
            "clientInfo":{"name":"omicflow","version":env!("CARGO_PKG_VERSION")}}),
                None,
                &mut String::new(),
            )
            .await?;
        if result["protocolVersion"] != 1
            || result
                .get("agentCapabilities")
                .is_some_and(|v| !v.is_object())
        {
            return Err("此程序不支持 ACP v1 的协商格式。".into());
        }
        let credentials = crate::models::CredentialSnapshot::read();
        let label = |value: &Value| {
            value
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 160
                        && !s.chars().any(char::is_control)
                        && !credentials.contains_key(s)
                })
                .map(str::to_owned)
        };
        Ok(PeerInfo {
            name: label(&result["agentInfo"]["name"]),
            auth_methods: result["authMethods"]
                .as_array()
                .into_iter()
                .flatten()
                .take(12)
                .filter_map(|method| label(&method["name"]))
                .collect(),
        })
    }

    async fn turn(
        &mut self,
        cwd: &Path,
        blocks: Value,
        mut stop: watch::Receiver<bool>,
    ) -> Result<Reply, String> {
        let mut text = String::new();
        let stopped = || Reply {
            text: String::new(),
            reason: "cancelled".into(),
        };
        if *stop.borrow() {
            return Ok(stopped());
        }
        let started = async {
            self.initialize().await?;
            self.request(
                "session/new",
                json!({"cwd":cwd,"mcpServers":[]}),
                None,
                &mut String::new(),
            )
            .await
        };
        let session = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(stopped()),
            result = timeout(START_TIMEOUT,started) => result.map_err(|_| "外部 Agent 初始化超时。")??,
        };
        let id = session["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .ok_or(INVALID)?;
        let result = tokio::select! {
            biased;
            _ = stop.changed() => None,
            result = timeout(TURN_TIMEOUT,self.request("session/prompt",json!({"sessionId":id,"prompt":blocks}),Some(id),&mut text)) => Some(result),
        };
        let reason = match result {
            Some(Ok(response)) => {
                let response = response?;
                response["stopReason"]
                    .as_str()
                    .filter(|reason| {
                        matches!(
                            *reason,
                            "end_turn"
                                | "max_tokens"
                                | "max_turn_requests"
                                | "refusal"
                                | "cancelled"
                        )
                    })
                    .ok_or(INVALID)?
                    .to_owned()
            }
            other => {
                let _ = timeout(Duration::from_millis(500),self.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":id}}))).await;
                if other.is_some() {
                    return Err("外部 Agent 在两分钟内未完成回复。".into());
                }
                "cancelled".to_owned()
            }
        };
        if reason == "end_turn" && text.trim().is_empty() {
            return Err("外部 Agent 结束了本轮，但没有返回文本。".into());
        }
        Ok(Reply { text, reason })
    }
}

struct Peer {
    child: tokio::process::Child,
    wire: Wire<BufReader<tokio::process::ChildStdout>, tokio::process::ChildStdin>,
    directory: tempfile::TempDir,
}

impl Peer {
    fn spawn(executable: &Path, args: &[String]) -> Result<Self, String> {
        let directory = tempfile::tempdir().map_err(|_| "无法创建外部 Agent 的临时工作目录。")?;
        let mut command = crate::model_credentials::command_without_model_keys(executable);
        command
            .args(args)
            .current_dir(directory.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut child = command
            .spawn()
            .map_err(|_| "无法启动外部 Agent，请核对程序路径及启动参数。")?;
        let input = BufReader::new(child.stdout.take().ok_or("无法连接标准输出。")?);
        let output = child.stdin.take().ok_or("无法连接标准输入。")?;
        Ok(Self {
            child,
            wire: Wire {
                input,
                output,
                sequence: 0,
            },
            directory,
        })
    }

    async fn close(mut self) {
        drop(self.wire);
        // Closing stdin lets a cooperative adapter shut down any workers it owns.
        if timeout(Duration::from_millis(500), self.child.wait())
            .await
            .is_err()
        {
            let _ = timeout(Duration::from_secs(2), self.child.kill()).await;
        }
    }
}

pub(super) async fn probe(executable: &Path, args: &[String]) -> Result<PeerInfo, String> {
    let mut peer = Peer::spawn(executable, args)?;
    let result = timeout(START_TIMEOUT, peer.wire.initialize())
        .await
        .map_err(|_| "外部 Agent 握手超时。");
    peer.close().await;
    result?
}

pub(super) async fn prompt(
    executable: &Path,
    args: &[String],
    blocks: Value,
    stop: watch::Receiver<bool>,
) -> Result<Reply, String> {
    let mut peer = Peer::spawn(executable, args)?;
    let result = peer.wire.turn(peer.directory.path(), blocks, stop).await;
    peer.close().await;
    result
}

#[cfg(test)]
mod tests;
