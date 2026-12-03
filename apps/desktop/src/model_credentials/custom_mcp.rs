use sha2::{Digest, Sha256};
const PREFIX: &str = "Kagent/custom-research-mcp/";

fn target(id: &str, endpoint: &str) -> String {
    format!("{PREFIX}{id}/{:x}", Sha256::digest(endpoint.as_bytes()))
}
pub(crate) fn load(id: &str, endpoint: &str) -> Result<Option<String>, String> {
    if cfg!(windows) {
        super::native::read(&target(id, endpoint))
    } else {
        Ok(None)
    }
}
pub(crate) fn set(id: &str, endpoint: &str, token: Option<&str>) -> Result<(), String> {
    let target = target(id, endpoint);
    match token {
        Some(value) if super::valid_key(value) => super::native::write(&target, value),
        Some(_) => Err("Bearer 凭据需要 1 至 2048 个可见 ASCII 字符。".into()),
        None => super::native::remove(&target),
    }
}
pub(crate) fn private_values() -> Vec<String> {
    super::native::entries(PREFIX)
        .into_iter()
        .map(|(_, token)| token)
        .collect()
}
