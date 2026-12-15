use super::DatabaseSearch;
use serde::{Deserialize, Serialize};

// This history travels with every live snapshot and continuation checkpoint.
const MAX_BATCHES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SearchBatch {
    /// One-based page within this query, including when retrying an offset.
    pub page: u64,
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<String>,
    #[serde(flatten)]
    pub result: BatchResult,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BatchResult {
    Pending,
    Succeeded { returned: usize },
    Failed { reason: String },
    Interrupted { reason: String },
    Cached { added: usize },
}

pub(super) fn is_zero(value: &usize) -> bool {
    *value == 0
}

// Adapters already reject configured keys. Also suppress common inline secrets
// before truncating, so their prefixes never become part of the receipt.
pub(super) fn display_text(value: &str, limit: usize) -> String {
    let lower = value.to_ascii_lowercase();
    let assignment = [
        "token",
        "password",
        "api_key",
        "api-key",
        "access_key",
        "secret",
        "密钥",
        "密码",
    ]
    .iter()
    .any(|name| {
        lower.match_indices(name).any(|(index, marker)| {
            lower[index + marker.len()..]
                .trim_start_matches([' ', '\t', '"', '\''])
                .starts_with(['=', ':', '：'])
        })
    });
    let key = lower
        .match_indices("sk-")
        .any(|(index, _)| !lower[..index].ends_with(|c: char| c.is_ascii_alphanumeric()));
    if assignment || key || lower.contains("bearer ") {
        return "〔已隐藏凭据〕".into();
    }
    match value.char_indices().nth(limit) {
        Some((end, _)) => format!("{}〔已截断〕", &value[..end]),
        None => value.to_owned(),
    }
}

impl DatabaseSearch {
    pub fn begin_batch(&mut self, page: u64, query: &str, filters: Option<String>) {
        self.begin();
        self.push_batch(page, query, filters, BatchResult::Pending);
    }

    /// A continuation can admit previously fetched rows without a new lookup.
    pub fn cached_batch(&mut self, page: u64, query: &str, filters: Option<String>, added: usize) {
        self.push_batch(page, query, filters, BatchResult::Cached { added });
    }

    fn push_batch(&mut self, page: u64, query: &str, filters: Option<String>, result: BatchResult) {
        if self.batches.is_empty() && self.omitted_batches == 0 {
            // Older receipts only report the number of pages read.
            self.omitted_batches = self.pages_read as usize;
        }
        if self.batches.len() >= MAX_BATCHES {
            let omitted = self.batches.len() + 1 - MAX_BATCHES;
            self.batches.drain(..omitted);
            self.omitted_batches = self.omitted_batches.saturating_add(omitted);
        }
        self.batches.push(SearchBatch {
            page,
            query: display_text(query, 640),
            filters: filters.map(|text| display_text(&text, 256)),
            result,
        });
    }

    pub(super) fn settle_batch(&mut self, result: BatchResult) {
        if let Some(batch) = self.batches.last_mut() {
            if batch.result == BatchResult::Pending {
                batch.result = result;
            }
        }
    }
}
