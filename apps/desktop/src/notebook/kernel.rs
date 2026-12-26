//! One private pipe per interpreter. Only the fixed bootstrap and quoted working
//! directory enter the login shell. Cell sources are sent over stdin afterwards.
use super::{ssh, Book, Language};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout},
};

pub(super) const MAX_PNG: usize = 512 * 1024;
pub(super) const MAX_TEXT: usize = 64 * 1024;
const MAX_LINE: usize = 2 * (MAX_PNG + MAX_TEXT * 2) + 32;
const BAD_FRAME: &str = "解释器返回格式错误或输出过大，已断开内核。";
const DISCONNECTED: &str =
    "内核已断开。请检查 SSH、工作目录、timeout 和解释器。执行结果未知，请先核对文件。";

pub(super) struct Process {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

pub(super) struct Frame {
    pub ok: bool,
    pub text: String,
    pub variables: String,
    pub image: Option<String>,
}

impl Process {
    pub(super) fn start(book: &Book, language: Language) -> Result<Self, String> {
        let (program, bootstrap) = match language {
            Language::Python => ("python3 -I -B -u -c", include_str!("kernel.py")),
            Language::R => ("Rscript --vanilla -e", include_str!("kernel.R")),
        };
        let shell = format!(
            "cd {} && exec timeout -k 3s 2h {} {}",
            ssh::quote_shell_arg(&book.workdir),
            program,
            ssh::quote_shell_arg(&bootstrap.replace("\r\n", "\n"))
        );
        let mut command = crate::model_credentials::command_without_model_keys("ssh");
        command.args(ssh::ssh_args(&book.host, &shell)?);
        #[cfg(all(test, windows))]
        if let Ok(distro) = ssh::TEST_WSL.try_with(Clone::clone) {
            command = crate::model_credentials::command_without_model_keys("wsl.exe");
            command.args(["-d", &distro, "--exec", "sh", "-c", &shell]);
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("无法启动 SSH：{e}"))?;
        let stdout = BufReader::new(child.stdout.take().ok_or(DISCONNECTED)?);
        Ok(Self { child, stdout })
    }

    pub(super) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) async fn cell(&mut self, code: &str) -> Result<Frame, String> {
        const DIGITS: &[u8] = b"0123456789abcdef";
        let mut request = Vec::with_capacity(code.len() * 2 + 1);
        for byte in code.bytes() {
            request.push(DIGITS[usize::from(byte >> 4)]);
            request.push(DIGITS[usize::from(byte & 15)]);
        }
        request.push(b'\n');
        let stdin = self.child.stdin.as_mut().ok_or(DISCONNECTED)?;
        let mut reply = Vec::new();
        tokio::time::timeout(Duration::from_secs(70), async {
            stdin.write_all(&request).await?;
            stdin.flush().await?;
            (&mut self.stdout)
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut reply)
                .await
        })
        .await
        .map_err(|_| "单元超时，已断开内核。执行结果未知，请先核对远端文件。")?
        .map_err(|_| DISCONNECTED)?;
        if reply.is_empty() {
            return Err(DISCONNECTED.into());
        }
        decode(&reply)
    }
}

fn unhex(bytes: &[u8], limit: usize) -> Result<Vec<u8>, &'static str> {
    if bytes.len() > limit * 2 || !bytes.len().is_multiple_of(2) {
        return Err(BAD_FRAME);
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let value = std::str::from_utf8(pair).map_err(|_| BAD_FRAME)?;
            u8::from_str_radix(value, 16).map_err(|_| BAD_FRAME)
        })
        .collect()
}

pub(super) fn decode(reply: &[u8]) -> Result<Frame, String> {
    let row = reply.strip_suffix(b"\n").ok_or(BAD_FRAME)?;
    let mut parts = row.split(|&b| b == b'\t');
    if parts.next() != Some(b"NB1") {
        return Err(BAD_FRAME.into());
    }
    let ok = match parts.next() {
        Some(b"ok") => true,
        Some(b"error") => false,
        _ => return Err(BAD_FRAME.into()),
    };
    let text = |field| String::from_utf8(unhex(field, MAX_TEXT)?).map_err(|_| BAD_FRAME);
    let text_output = text(parts.next().ok_or(BAD_FRAME)?)?;
    let variables = text(parts.next().ok_or(BAD_FRAME)?)?;
    let bytes = unhex(parts.next().ok_or(BAD_FRAME)?, MAX_PNG)?;
    if parts.next().is_some() {
        return Err(BAD_FRAME.into());
    }
    let image = if bytes.is_empty() {
        None
    } else {
        let reader = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .map_err(|_| BAD_FRAME)?;
        let (w, h) = reader.info().size();
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return Err(BAD_FRAME.into());
        }
        Some(STANDARD.encode(&bytes))
    };
    Ok(Frame {
        ok,
        text: text_output,
        variables,
        image,
    })
}
