//! Scan bounded pages of a single tmux job's byte logs into locatable findings.
use crate::job_output::{classify, Level, Stream};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

const PAGE_BYTES: usize = 8192;
const BLOCK: usize = 512;
const CONTEXT: usize = 96;
const EXCERPT: usize = BLOCK + 2 * CONTEXT;

#[derive(Debug, Deserialize)]
pub struct OutputPage {
    pub operation_id: String,
    pub stdout: OutputSlice,
    pub stderr: OutputSlice,
    pub complete: bool,
}

#[derive(Debug, Deserialize)]
pub struct OutputSlice {
    pub offset: u64,
    pub end: u64,
    pub data: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamCursor {
    pub offset: u64,
    observed_end: u64,
    sealed: bool,
    line_start: u64,
    block: Vec<u8>,
    preceding: Vec<u8>,
    excerpt: Option<Excerpt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Excerpt {
    level: Level,
    start: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Finding {
    pub stream: String,
    pub offset: u64,
    pub end: u64,
    pub kind: String,
    pub text: String,
}

impl OutputSlice {
    fn validated_bytes(&self, cursor: &StreamCursor, complete: bool) -> Result<Vec<u8>, String> {
        cursor.validate()?;
        if self.offset != cursor.offset || self.end < cursor.observed_end {
            return Err("日志游标或文件长度与检查点不一致".into());
        }
        if self.data.len() > PAGE_BYTES.div_ceil(3) * 4 {
            return Err("作业日志页超出大小限制".into());
        }
        let bytes = STANDARD.decode(&self.data).map_err(|_| "日志页编码无效")?;
        let next = self
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or("日志字节位置溢出")?;
        if bytes.len() > PAGE_BYTES
            || next > self.end
            || (complete && next != self.end)
            || (bytes.is_empty() && next < self.end)
            || (cursor.sealed && (!complete || !bytes.is_empty()))
        {
            return Err("作业日志页的范围或终态标记无效".into());
        }
        Ok(bytes)
    }
}

// Logs are presented as a single line of text. Explicitly neutralize terminal
// controls and directional formatting, including in copied text.
fn display(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .map(|c| match c {
            '\t' => ' ',
            '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

impl StreamCursor {
    /// Check local checkpoint invariants before accepting the offset for a
    /// remote read. At rest, only full blocks have been classified.
    pub fn validate(&self) -> Result<(), String> {
        const INVALID: &str = "作业日志检查点无效";
        let line_len = self.offset.checked_sub(self.line_start).ok_or(INVALID)?;
        let remainder = (line_len % BLOCK as u64) as usize;
        let classified_end = self.offset - remainder as u64;
        let preceding = if line_len >= BLOCK as u64 { CONTEXT } else { 0 };
        if self.offset > self.observed_end
            || self.block.len() != remainder
            || self.preceding.len() != preceding
            || (self.sealed && (self.observed_end != self.offset || line_len != 0))
        {
            return Err(INVALID.into());
        }
        if let Some(excerpt) = &self.excerpt {
            let available = classified_end.checked_sub(excerpt.start).ok_or(INVALID)?;
            if excerpt.level == Level::Output
                || excerpt.start < self.line_start
                || available < BLOCK as u64
                || excerpt.bytes.len() as u64 != available.min(EXCERPT as u64)
            {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    /// Classify fixed-size blocks so page boundaries and restarts do not
    /// affect which portion of a long line is presented. Keep the strongest
    /// hint and some neighboring bytes, even if it occurs far into the line.
    fn scan_block(&mut self, stream: Stream) {
        if self.block.is_empty() {
            return;
        }
        let start = self.offset - self.block.len() as u64;
        let mut tail = self.preceding.iter().map(u8::to_ascii_lowercase).collect();
        let level = classify(&mut tail, &self.block, stream);
        let meaningful = match level {
            Level::Output => false,
            Level::Diagnostic => !String::from_utf8_lossy(&self.block).trim().is_empty(),
            _ => true,
        };
        if meaningful && self.excerpt.as_ref().is_none_or(|e| level > e.level) {
            let bytes = [self.preceding.as_slice(), self.block.as_slice()].concat();
            self.excerpt = Some(Excerpt {
                level,
                start: start - self.preceding.len() as u64,
                bytes,
            });
        } else if let Some(e) = &mut self.excerpt {
            if e.start + e.bytes.len() as u64 == start {
                let keep = (EXCERPT - e.bytes.len()).min(self.block.len());
                e.bytes.extend_from_slice(&self.block[..keep]);
            }
        }
        let keep_from = self.block.len().saturating_sub(CONTEXT);
        self.preceding.clear();
        self.preceding.extend_from_slice(&self.block[keep_from..]);
        self.block.clear();
    }

    fn finish_line(&mut self, stream: Stream, newline: bool, findings: &mut Vec<Finding>) {
        self.scan_block(stream);
        let content_end = self.offset;
        self.offset += u64::from(newline);
        if let Some(excerpt) = self.excerpt.take() {
            let stream = match stream {
                Stream::Stdout => "stdout",
                Stream::Stderr => "stderr",
            };
            let kind = match excerpt.level {
                Level::ErrorHint => "error",
                Level::WarningHint => "warning",
                Level::Diagnostic | Level::Output => "diagnostic",
            };
            let truncated = excerpt.start + excerpt.bytes.len() as u64 != content_end;
            let bytes = if !truncated && newline {
                excerpt.bytes.strip_suffix(b"\r").unwrap_or(&excerpt.bytes)
            } else {
                &excerpt.bytes
            };
            let mut text = display(bytes);
            if excerpt.start > self.line_start {
                text.insert(0, '…');
            }
            if truncated {
                text.push('…');
            }
            findings.push(Finding {
                stream: stream.into(),
                offset: self.line_start,
                end: self.offset,
                kind: kind.into(),
                text,
            });
        }
        self.line_start = self.offset;
        self.preceding.clear();
    }

    fn advance(
        &mut self,
        bytes: &[u8],
        end: u64,
        complete: bool,
        stream: Stream,
        findings: &mut Vec<Finding>,
    ) {
        for fragment in bytes.split_inclusive(|&byte| byte == b'\n') {
            let newline = fragment.ends_with(b"\n");
            let mut content = fragment.strip_suffix(b"\n").unwrap_or(fragment);
            while !content.is_empty() {
                let n = (BLOCK - self.block.len()).min(content.len());
                self.block.extend_from_slice(&content[..n]);
                self.offset += n as u64;
                content = &content[n..];
                if self.block.len() == BLOCK {
                    self.scan_block(stream);
                }
            }
            if newline {
                self.finish_line(stream, true, findings);
            }
        }
        if complete && self.offset != self.line_start {
            self.finish_line(stream, false, findings);
        }
        self.observed_end = end;
        self.sealed = complete;
    }
}

/// Return one finding per noteworthy line. Ranges are byte offsets into the
/// original stream, inclusive of the newline, with an exclusive end. An
/// unterminated last line is finalized only by a completed page. Validate both
/// streams before consuming either; persist the resulting cursors and findings
/// in one transaction to resume without duplicates.
pub fn scan_page(
    operation: &str,
    page: &OutputPage,
    stdout: &mut StreamCursor,
    stderr: &mut StreamCursor,
) -> Result<Vec<Finding>, String> {
    if page.operation_id != operation || operation.is_empty() {
        return Err("日志页所属作业与请求不一致".into());
    }
    let out = page.stdout.validated_bytes(stdout, page.complete)?;
    let err = page.stderr.validated_bytes(stderr, page.complete)?;
    let mut findings = Vec::new();
    stdout.advance(
        &out,
        page.stdout.end,
        page.complete,
        Stream::Stdout,
        &mut findings,
    );
    stderr.advance(
        &err,
        page.stderr.end,
        page.complete,
        Stream::Stderr,
        &mut findings,
    );
    Ok(findings)
}

#[cfg(test)]
mod tests;
