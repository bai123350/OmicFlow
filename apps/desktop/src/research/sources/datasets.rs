use super::{Record, Source};

pub(super) const SOURCES: &[Source] = &[];

pub(super) async fn search(_source: &str, _query: &str) -> Result<Vec<Record>, String> {
    Err("未知的科研来源。".into())
}
