//! Consume the remote tmux follower's JSON lines on a background reader.
//! Each invocation is bound by its caller to one host and operation.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offsets {
    pub stdout: u64,
    pub stderr: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    Output,
    Diagnostic,
    WarningHint,
    ErrorHint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Finished(i32),
    NeedsReconciliation(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum JobEvent {
    Output {
        stream: Stream,
        offset: u64,
        bytes: Vec<u8>,
        level: Level,
    },
    Ended(Outcome),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Frame {
    Output {
        stream: Stream,
        offset: u64,
        next_offset: u64,
        data: String,
    },
    Finished {
        exit_code: i32,
        stdout_offset: u64,
        stderr_offset: u64,
    },
    Unknown {
        reason: String,
        stdout_offset: u64,
        stderr_offset: u64,
    },
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// Keep only enough recent bytes to recognize keywords split between frames.
pub(crate) fn classify(tail: &mut Vec<u8>, bytes: &[u8], stream: Stream) -> Level {
    const ERRORS: &[&str] = &["error", "fatal", "panic", "traceback", "错误", "报错"];
    const WARNINGS: &[&str] = &["warning", "warn:", "警告"];
    let previous = tail.len();
    tail.extend(bytes.iter().map(u8::to_ascii_lowercase));
    let contains = |patterns: &[&str]| {
        patterns.iter().any(|word| {
            let start = previous.saturating_sub(word.len() - 1);
            tail[start..]
                .windows(word.len())
                .any(|w| w == word.as_bytes())
        })
    };
    let level = if contains(ERRORS) {
        Level::ErrorHint
    } else if contains(WARNINGS) {
        Level::WarningHint
    } else if stream == Stream::Stderr {
        Level::Diagnostic
    } else {
        Level::Output
    };
    let discard = tail.len().saturating_sub(8);
    tail.drain(..discard);
    level
}

/// Delivers each chunk immediately, including output without a newline.
/// Acknowledge only after saving the event. On EOF without a verified receipt,
/// resume the same operation at the last acknowledged byte offsets.
pub fn follow_output(
    mut reader: impl BufRead,
    cursor: &mut Offsets,
    mut acknowledge: impl FnMut(JobEvent) -> io::Result<()>,
) -> io::Result<Outcome> {
    const MAX_FRAME: usize = 256 * 1024;
    let mut stdout_tail = Vec::new();
    let mut stderr_tail = Vec::new();
    let mut line = Vec::new();
    let (outcome, stdout_offset, stderr_offset) = loop {
        line.clear();
        let count = reader
            .by_ref()
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "job receipt not received",
            ));
        }
        if count > MAX_FRAME {
            return Err(invalid("oversized job event"));
        }
        match serde_json::from_slice(&line)? {
            Frame::Output {
                stream,
                offset,
                next_offset,
                data,
            } => {
                let (position, tail) = match stream {
                    Stream::Stdout => (&mut cursor.stdout, &mut stdout_tail),
                    Stream::Stderr => (&mut cursor.stderr, &mut stderr_tail),
                };
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|_| invalid("invalid output encoding"))?;
                if bytes.is_empty()
                    || offset != *position
                    || offset.checked_add(bytes.len() as u64) != Some(next_offset)
                {
                    return Err(invalid("job output offsets do not match"));
                }
                let level = classify(tail, &bytes, stream);
                acknowledge(JobEvent::Output {
                    stream,
                    offset,
                    bytes,
                    level,
                })?;
                *position = next_offset;
            }
            Frame::Finished {
                exit_code,
                stdout_offset,
                stderr_offset,
            } => break (Outcome::Finished(exit_code), stdout_offset, stderr_offset),
            Frame::Unknown {
                reason,
                stdout_offset,
                stderr_offset,
            } => {
                break (
                    Outcome::NeedsReconciliation(reason),
                    stdout_offset,
                    stderr_offset,
                )
            }
        }
    };
    if stdout_offset != cursor.stdout || stderr_offset != cursor.stderr {
        return Err(invalid(
            "terminal event offsets differ from acknowledged output",
        ));
    }
    acknowledge(JobEvent::Ended(outcome.clone()))?;
    Ok(outcome)
}
