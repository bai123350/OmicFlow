use super::{Command, Kind, Message, MAX_TEXT};
use crate::models;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Child,
    sync::mpsc,
    time::{timeout, Duration},
};

const SCRIPT: &str = include_str!("speech.ps1");
const NO_ENGINE: &str =
    "无法启动 Windows 离线语音。请检查系统语音包、麦克风权限和 PowerShell 设置。";
const PIPE_ERROR: &str = "本机语音服务连接已中断。";
const INVALID_EVENT: &str = "本机语音服务返回的消息无效。";

#[cfg(windows)]
fn launch(script: &str) -> Result<Child, String> {
    use crate::servers::environment::{windows_system_directory, POWERSHELL};
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::process::Stdio;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let system_dir = windows_system_directory()?;
    let mut command =
        crate::model_credentials::command_without_model_keys(system_dir.join(POWERSHELL));
    // Keep only standard OS locations for SAPI. Never inherit user-supplied module paths
    // or start in the research project's directory. Speech is data on stdin, not code.
    command.env_clear().current_dir(&system_dir);
    for key in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramData",
        "ProgramFiles",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encoded,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| NO_ENGINE.to_owned())
}

#[cfg(not(windows))]
fn launch(_script: &str) -> Result<Child, String> {
    Err(NO_ENGINE.into())
}

fn decode(line: &str) -> Result<Message, String> {
    let mut msg: Message = serde_json::from_str(line).map_err(|_| INVALID_EVENT)?;
    if msg.text.chars().count() > MAX_TEXT
        || msg.kind == Kind::Stopped
        || (msg.kind == Kind::Final && msg.text.trim().is_empty())
    {
        return Err(INVALID_EVENT.into());
    }
    if matches!(msg.kind, Kind::Final | Kind::Partial) && models::contains_provider_key(&msg.text) {
        msg.kind = Kind::Warning;
        msg.text = "输入包含模型凭据，已忽略。".into();
    }
    if msg.kind == Kind::Error {
        return Err(msg.text);
    }
    Ok(msg)
}

pub(super) async fn run(
    language: String,
    mut commands: mpsc::Receiver<Command>,
    mut receive: impl FnMut(Message) -> Result<(), String>,
) -> Result<(), String> {
    let mut child = launch(SCRIPT)?;
    let mut input = child.stdin.take().ok_or(PIPE_ERROR)?;
    let mut lines = BufReader::new(child.stdout.take().ok_or(PIPE_ERROR)?).lines();
    input
        .write_all(format!("{language}\n").as_bytes())
        .await
        .map_err(|_| PIPE_ERROR)?;
    let first = timeout(Duration::from_secs(20), lines.next_line())
        .await
        .map_err(|_| "Windows 语音服务启动超时，请检查语音包和音频设备。")?
        .map_err(|_| NO_ENGINE)?
        .ok_or(NO_ENGINE)?;
    receive(decode(&first)?)?;
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let line = line.map_err(|_| PIPE_ERROR)?.ok_or(PIPE_ERROR)?;
                receive(decode(&line)?)?;
            }
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let mut payload = serde_json::to_vec(&command).map_err(|_| INVALID_EVENT)?;
                payload.push(b'\n');
                timeout(Duration::from_secs(3), input.write_all(&payload)).await
                    .map_err(|_| PIPE_ERROR)?.map_err(|_| PIPE_ERROR)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_fields_and_unknown_messages_cannot_enter_via_speech_pipe() {
        assert!(decode(r#"{"kind":"final","text":"abc","voice_id":"other"}"#).is_err());
        assert!(decode(r#"{"kind":"invoke"}"#).is_err());
        assert!(decode(r#"{"kind":"final","text":" "}"#).is_err());
        assert!(decode(r#"{"kind":"stopped"}"#).is_err());
        assert_eq!(
            decode(r#"{"kind":"partial","text":"打开"}"#).unwrap().kind,
            Kind::Partial
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires Windows zh-CN speech recognition and synthesis packs"]
    async fn local_speech_roundtrip_without_microphone_or_speaker() {
        // Substitute only audio devices and end-of-stream handling. Exercise the real
        // recognizer, speech synthesizer, IPC, event loop and playback completion.
        let fixture = SCRIPT
            .replace(
                "$recognizer.SetInputToDefaultAudioDevice()",
                r#"
            if (!$synth) { throw 'test needs local Chinese voice' }
            $wave = [IO.MemoryStream]::new()
            $synth.SetOutputToWaveStream($wave)
            $synth.Speak('打开第二篇')
            $synth.SetOutputToNull()
            $wave.Position = 0
            $recognizer.SetInputToWaveStream($wave)
            "#,
            )
            .replace("throw 'recognition ended'", "$done = $true");
        assert!(!fixture.contains("SetInputToDefaultAudioDevice"));
        let mut child = launch(&fixture).unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input.write_all(b"zh-CN\n").await.unwrap();
        let mut recognized = false;
        let mut speaking = false;
        timeout(Duration::from_secs(30), async {
            loop {
                let line = lines.next_line().await.unwrap().unwrap();
                let msg = decode(&line).unwrap();
                match msg.kind {
                    Kind::Final => {
                        assert_eq!(msg.text, "打开第二篇");
                        assert!(!recognized);
                        recognized = true;
                        let payload = serde_json::to_string(&Command::Play {
                            text: "本机合成测试".into(),
                            playback_id: "test".into(),
                        })
                        .unwrap();
                        input
                            .write_all(format!("{payload}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    Kind::Speaking => {
                        assert_eq!(msg.playback_id.as_deref(), Some("test"));
                        speaking = true;
                    }
                    Kind::Ended => {
                        assert!(recognized && speaking);
                        assert_eq!(msg.playback_id.as_deref(), Some("test"));
                        break;
                    }
                    _ => (),
                }
            }
        })
        .await
        .unwrap();
    }
}
